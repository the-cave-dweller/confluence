// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "VideoLink.h"

#include "Log.h"

#include <QTransform>
#include <QtEndian>
#include <gst/gst.h>
#include <optional>

namespace {

// What turns the peer's H.264 into pictures in ordinary memory. A decoder of
// the device itself, which `decodebin` would take first on a phone, keeps its
// pictures where nothing here can read them, and none is shown.
QString decoder()
{
    static const struct {
        const char *name, *description;
    } KNOWN[] = {
        // One thread: more of them hold pictures back.
        {"avdec_h264", "avdec_h264 max-threads=1"},
        {"openh264dec", "openh264dec"},
        {"droidvdec", "droidvdec ! video/x-raw,format=I420"},
    };
    if (!cameras::startGStreamer())
        return QStringLiteral("decodebin");
    for (const auto &known : KNOWN) {
        if (GstElementFactory *factory = gst_element_factory_find(known.name)) {
            gst_object_unref(factory);
            return QLatin1String(known.description);
        }
    }
    return QStringLiteral("decodebin");
}

constexpr int HEADER = 13;
constexpr quint32 MAX_PAYLOAD = 4 * 1024 * 1024;
constexpr int MAX_SIDE = 16'384;

// One of the pictures of the decoder, as far as it is there: a line for what it
// is, one for its size and one for how many shades it has, and then its points.
struct Decoded {
    QSize size;
    // Where the points begin, and how many bytes they are.
    qsizetype begin = 0, bytes = 0;
    bool odd = false;
};

std::optional<Decoded> decodedAt(const QByteArray &data, qsizetype at)
{
    qsizetype ends[3];
    for (qsizetype from = at, i = 0; i < 3; from = ends[i++] + 1) {
        ends[i] = data.indexOf('\n', from);
        if (ends[i] < 0)
            return {};
    }
    const QList<QByteArray> sides = data.mid(ends[0] + 1, ends[1] - ends[0] - 1).split(' ');
    Decoded out;
    if (sides.size() == 2)
        out.size = {sides[0].toInt(), sides[1].toInt()};
    out.begin = ends[2] + 1;
    out.bytes = qsizetype(out.size.width()) * out.size.height() * 3;
    out.odd = data.mid(at, ends[0] - at) != "P6" || data.mid(ends[1] + 1, ends[2] - ends[1] - 1) != "255" || out.size.isEmpty() || out.size.width() > MAX_SIDE || out.size.height() > MAX_SIDE;
    return out;
}

} // namespace

VideoLink::VideoLink(const QString &socket, QObject *parent)
    : QObject(parent)
    , capture_(Capture::make())
{
    connect(&socket_, &QLocalSocket::readyRead, this, &VideoLink::readSocket);
    connect(&socket_, &QLocalSocket::errorOccurred, this, [this] { qCWarning(LOG) << "[video] socket:" << socket_.errorString(); });
    socket_.connectToServer(socket);

    decoder_.setProcessChannelMode(QProcess::ForwardedErrorChannel);
    connect(&decoder_, &QProcess::readyReadStandardOutput, this, &VideoLink::readDecoder);
    connect(&decoder_, &QProcess::errorOccurred, this, [this] { qCWarning(LOG) << "[video] decoder:" << decoder_.errorString(); });
    // Each picture goes with its size: that changes when the peer takes another
    // camera, or turns it.
    decoder_.start(QStringLiteral("gst-launch-1.0"),
        QProcess::splitCommand(QStringLiteral("-q fdsrc fd=0 do-timestamp=true ! video/x-h264,stream-format=byte-stream ! h264parse ! %1"
                                              " ! videoconvert ! video/x-raw,format=RGB ! pnmenc ! fdsink fd=1 sync=false")
                                   .arg(decoder())));
    qCInfo(LOG) << "[video] the peer's pictures are decoded by" << decoder();

    connect(capture_.get(), &Capture::encoded, this, &VideoLink::sendPicture);
    connect(capture_.get(), &Capture::seen, this, [this](const QImage &picture) {
        capture_->shown();
        Q_EMIT localPicture(picture);
    });
    connect(capture_.get(), &Capture::paused, this, [this] {
        sendPacket(Paused, 0, {});
        Q_EMIT localPicture({});
    });
    connect(capture_.get(), &Capture::opened, this, &VideoLink::opened);
    connect(capture_.get(), &Capture::failed, this, &VideoLink::failed);
    connect(capture_.get(), &Capture::lost, this, &VideoLink::lost);
}

VideoLink::~VideoLink()
{
    // It lets go of the camera on a thread of its own.
    capture_->finish();
    decoder_.disconnect(this);
    decoder_.kill();
    decoder_.waitForFinished(1000);
    socket_.disconnect(this);
    socket_.abort();
}

void VideoLink::sendPicture(bool key, quint64 ms, const QByteArray &picture)
{
    // A stuck reader loses pictures instead of filling the memory. Those that
    // follow need the lost ones: it goes on with one that needs none.
    if (socket_.state() != QLocalSocket::ConnectedState || socket_.bytesToWrite() >= MAX_PAYLOAD) {
        broken_ = true;
        asked_ = false;
        return;
    }
    if (broken_ && !key) {
        if (!std::exchange(asked_, true))
            capture_->askForKey();
        return;
    }
    broken_ = false;
    sendPacket(key ? Key : Delta, ms, picture);
}

void VideoLink::sendPacket(Kind kind, quint64 ms, const QByteArray &payload)
{
    if (socket_.state() != QLocalSocket::ConnectedState)
        return;
    char header[HEADER];
    header[0] = char(kind);
    qToBigEndian<quint64>(ms, header + 1);
    qToBigEndian<quint32>(quint32(payload.size()), header + 9);
    socket_.write(header, HEADER);
    socket_.write(payload);
}

void VideoLink::readSocket()
{
    while (socket_.bytesAvailable() >= HEADER) {
        const QByteArray header = socket_.peek(HEADER);
        const quint32 length = qFromBigEndian<quint32>(header.constData() + 9);
        if (length > MAX_PAYLOAD) {
            qCWarning(LOG) << "[video] bad packet from the daemon";
            socket_.abort();
            return;
        }
        if (socket_.bytesAvailable() < qint64(HEADER + length))
            return;
        socket_.skip(HEADER);
        const QByteArray payload = socket_.read(length);
        switch (Kind(header[0])) {
        case Delta:
        case Key:
            decoder_.write(payload);
            break;
        case Paused:
            Q_EMIT remotePicture({});
            break;
        case Rotation:
            turns_ = payload.isEmpty() ? 0 : payload[0] & 3;
            break;
        case KeyRequest:
            // The peer lost pictures: the encoder is to start afresh.
            capture_->askForKey();
            break;
        default: // from a later version of the daemon
            break;
        }
    }
}

void VideoLink::readDecoder()
{
    decoded_ += decoder_.readAllStandardOutput();
    QImage last;
    qsizetype at = 0;
    while (const std::optional<Decoded> next = decodedAt(decoded_, at)) {
        if (next->odd) {
            qCWarning(LOG) << "[video] unexpected output of the decoder";
            decoder_.kill();
            decoded_.clear();
            return;
        }
        const qsizetype end = next->begin + next->bytes;
        if (decoded_.size() < end)
            break;
        // Only the newest one is worth showing.
        if (decoded_.size() < end + next->bytes)
            last = QImage(reinterpret_cast<const uchar *>(decoded_.constData()) + next->begin, next->size.width(), next->size.height(), next->size.width() * 3, QImage::Format_RGB888).convertToFormat(QImage::Format_RGB32);
        at = end;
    }
    decoded_.remove(0, at);
    if (!last.isNull())
        Q_EMIT remotePicture(turns_ ? last.transformed(QTransform().rotate(90 * turns_)) : last);
}
