// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "VideoLink.h"

#include "Programs.h"
#include "Tests.h"

#include <QLocalServer>
#include <QSignalSpy>
#include <QtEndian>

// The pictures of a call, from the daemon's packets to the screen. What
// decodes them here answers each packet with the same picture: two pixels side
// by side, a white one and a black one.
class VideoTest : public QObject
{
    Q_OBJECT
    QLocalServer server_;
    std::unique_ptr<QLocalSocket> daemon_;
    std::unique_ptr<VideoLink> video_;
    QList<QImage> pictures_;

    enum Kind { Delta = 0, Key = 1, Paused = 3, Rotation = 4, Bitrate = 5, Later = 99 };
    void send(Kind kind, const QByteArray &payload)
    {
        QByteArray header(13, '\0');
        header[0] = char(kind);
        qToBigEndian<quint32>(quint32(payload.size()), header.data() + 9);
        daemon_->write(header + payload);
        daemon_->flush();
    }
    // The next picture, row by row: `#` is white.
    QStringList picture()
    {
        pictures_.clear();
        send(Key, "x");
        if (!QTest::qWaitFor([this] { return !pictures_.isEmpty(); }))
            return {};
        const QImage image = pictures_.last();
        QStringList out;
        for (int y = 0; y < image.height(); ++y) {
            QString row;
            for (int x = 0; x < image.width(); ++x)
                row += QLatin1Char(image.pixelColor(x, y).lightness() > 200 ? '#' : image.pixelColor(x, y).lightness() < 50 ? '.' : '?');
            out.append(row);
        }
        return out;
    }

private Q_SLOTS:
    void init()
    {
        standIn("gst-launch-1.0", R"sh(printf 'YUV4MPEG2 W2 H1 F15:1 C420jpeg\n'
while [ -n "$(head -c 1)" ]; do printf 'FRAME\n\353\020\200\200'; done
)sh");
        const QString path = QDir::homePath() + QStringLiteral("/video.sock");
        QLocalServer::removeServer(path);
        QVERIFY(server_.listen(path));
        video_ = std::make_unique<VideoLink>(path, false, nullptr);
        connect(video_.get(), &VideoLink::remotePicture, this, [this](const QImage &picture) { pictures_.append(picture); });
        QVERIFY(server_.waitForNewConnection(5000));
        daemon_.reset(server_.nextPendingConnection());
    }
    void cleanup()
    {
        video_.reset();
        daemon_.reset();
        server_.close();
    }

    void thePeersPicturesAreTurnedAsItAsks()
    {
        QCOMPARE(picture(), QStringList{"#."});
        // Clockwise, in quarter turns.
        send(Rotation, QByteArray(1, 1));
        QCOMPARE(picture(), (QStringList{"#", "."}));
        send(Rotation, QByteArray(1, 2));
        QCOMPARE(picture(), QStringList{".#"});
        send(Rotation, QByteArray(1, 3));
        QCOMPARE(picture(), (QStringList{".", "#"}));
        send(Rotation, QByteArray(1, 4));
        QCOMPARE(picture(), QStringList{"#."});
        send(Rotation, QByteArray(1, 1));
        send(Rotation, {});
        QCOMPARE(picture(), QStringList{"#."});
    }

    void aPacketOfALaterVersionIsSkipped()
    {
        send(Bitrate, QByteArray(4, 1));
        send(Later, "anything");
        QCOMPARE(picture(), QStringList{"#."});
        send(Paused, {});
        QTRY_VERIFY(pictures_.last().isNull());
    }
};

CONFLUENCE_TEST(VideoTest, "video")
#include "video.moc"
