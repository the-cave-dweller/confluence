// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "VideoLink.h"

#include "Programs.h"
#include "Tests.h"

#include <QLocalServer>
#include <QSignalSpy>
#include <QtEndian>

// The pictures of a call, from the daemon's packets to the screen. What
// decodes them here answers each packet with the same picture: two pixels side
// by side, a white one and a black one. For a `u` the white one is on top.
class VideoTest : public QObject
{
    Q_OBJECT
    QLocalServer server_;
    std::unique_ptr<QLocalSocket> daemon_;
    std::unique_ptr<VideoLink> video_;
    QList<QImage> pictures_;
    QByteArray read_;

    enum Kind { Delta = 0, Key = 1, KeyRequest = 2, Paused = 3, Rotation = 4, Bitrate = 5, Later = 99 };
    struct Packet {
        Kind kind;
        quint64 ms;
        QByteArray payload;
    };
    // What came from this side since the last time.
    QList<Packet> sent()
    {
        read_ += daemon_->readAll();
        QList<Packet> out;
        for (;;) {
            const qsizetype size = read_.size() < 13 ? 0 : qsizetype(qFromBigEndian<quint32>(read_.constData() + 9));
            if (read_.size() < 13 + size)
                return out;
            out.append({Kind(read_[0]), qFromBigEndian<quint64>(read_.constData() + 1), read_.mid(13, size)});
            read_.remove(0, 13 + size);
        }
    }
    // The next packets, up to the first one that is as wanted.
    template <typename Wanted>
    QList<Packet> until(const Wanted &wanted)
    {
        QList<Packet> out;
        const bool came = QTest::qWaitFor([&] {
            for (const Packet &packet : sent()) {
                out.append(packet);
                if (wanted(packet))
                    return true;
            }
            return false;
        }, 10'000);
        return came ? out : QList<Packet>();
    }
    static Shot shot(const char *id, Camera::Facing facing, const char *source, int turns = 0) { return {{id, id, facing, QString::fromLatin1(source), nullptr, false}, turns}; }
    static inline const char *const BARS = "videotestsrc is-live=true pattern=smpte";
    void send(Kind kind, const QByteArray &payload)
    {
        QByteArray header(13, '\0');
        header[0] = char(kind);
        qToBigEndian<quint32>(quint32(payload.size()), header.data() + 9);
        daemon_->write(header + payload);
        daemon_->flush();
    }
    // The next picture, row by row: `#` is white.
    QStringList picture(const char *encoded = "x")
    {
        pictures_.clear();
        send(Key, encoded);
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
        standIn("gst-launch-1.0", R"sh(while one=$(head -c 1); [ -n "$one" ]; do
    if [ "$one" = u ]; then printf 'P6\n1 2\n255\n\377\377\377\0\0\0'; else printf 'P6\n2 1\n255\n\377\377\377\0\0\0'; fi
done
)sh");
        const QString path = QDir::homePath() + QStringLiteral("/video.sock");
        QLocalServer::removeServer(path);
        QVERIFY(server_.listen(path));
        video_ = std::make_unique<VideoLink>(path);
        connect(video_.get(), &VideoLink::remotePicture, this, [this](const QImage &picture) { pictures_.append(picture); });
        QVERIFY(server_.waitForNewConnection(5000));
        daemon_.reset(server_.nextPendingConnection());
    }
    void cleanup()
    {
        read_.clear();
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

    // As when the peer takes another camera, or turns it.
    void thePeersPicturesMayChangeTheirSize()
    {
        QCOMPARE(picture(), QStringList{"#."});
        QCOMPARE(picture("u"), (QStringList{"#", "."}));
        send(Rotation, QByteArray(1, 1));
        QCOMPARE(picture("u"), QStringList{".#"});
        QCOMPARE(picture(), (QStringList{"#", "."}));
    }

    void aPacketOfALaterVersionIsSkipped()
    {
        send(Bitrate, QByteArray(4, 1));
        send(Later, "anything");
        QCOMPARE(picture(), QStringList{"#."});
        send(Paused, {});
        QTRY_VERIFY(pictures_.last().isNull());
    }

    void theTimeOfThePicturesNeverGoesBack()
    {
        Capture::Clock clock;
        const quint64 first = clock.start();
        // One camera sent more than there was time for.
        clock.sent(first + 60'000);
        QCOMPARE(clock.start(), first + 60'001);
        QTest::qSleep(5);
        QCOMPARE(clock.start(), first + 60'001);
        clock.sent(first + 60'001);
        QCOMPARE(clock.start(), first + 60'002);
    }

    void aChangeOfCameraBeginsWithAKeyPicture()
    {
        if (!withoutDevices())
            QSKIP("GStreamer lacks a plugin here");
        QSignalSpy opened(video_.get(), &VideoLink::opened);
        const quint64 first = video_->open(shot("f", Camera::Front, BARS), {});
        QTRY_COMPARE_WITH_TIMEOUT(opened.size(), 1, 10'000);
        QCOMPARE(opened[0][0].toULongLong(), first);
        QList<Packet> all = until([](const Packet &packet) { return packet.kind == Delta; });
        QVERIFY(all.size() > 1);
        QCOMPARE(all.first().kind, Key);
        // It stands by itself: how to decode it goes with it.
        QVERIFY(all.first().payload.contains(QByteArray::fromHex("00000001") + char(0x67)));

        const quint64 second = video_->open(shot("b", Camera::Back, "videotestsrc is-live=true pattern=snow"), {});
        QTRY_COMPARE_WITH_TIMEOUT(opened.size(), 2, 10'000);
        QCOMPARE(opened[1][0].toULongLong(), second);
        // The first key picture is no later than the first of the new camera.
        // There is nothing in between: the peer keeps the last picture.
        const QList<Packet> change = until([](const Packet &packet) { return packet.kind == Key; });
        QVERIFY(!change.isEmpty());
        for (const Packet &packet : change)
            QVERIFY(packet.kind == Delta || packet.kind == Key);
        all += change;
        all += until([](const Packet &packet) { return packet.kind == Delta; });
        for (qsizetype i = 1; i < all.size(); ++i)
            QVERIFY(all[i].ms >= all[i - 1].ms);

        // So does another turn of the same one.
        until([](const Packet &packet) { return packet.kind == Delta; });
        video_->open(shot("b", Camera::Back, "videotestsrc is-live=true pattern=snow", 1), {});
        QTRY_COMPARE_WITH_TIMEOUT(opened.size(), 3, 10'000);
        QVERIFY(!until([](const Packet &packet) { return packet.kind == Key; }).isEmpty());

        // The peer is told when there are no more.
        video_->close();
        QVERIFY(!until([](const Packet &packet) { return packet.kind == Paused; }).isEmpty());
        QTest::qWait(200);
        QVERIFY(sent().isEmpty());
    }

    void aKeyPictureIsMadeWhenItIsAskedFor()
    {
        if (!withoutDevices())
            QSKIP("GStreamer lacks a plugin here");
        video_->open(shot("b", Camera::Back, BARS), {});
        const auto key = [](const Packet &packet) { return packet.kind == Key; };
        QVERIFY(!until(key).isEmpty());
        for (int i = 0; i < 3; ++i) {
            // Without that the next one takes two seconds: 30 pictures.
            QVERIFY(!until([](const Packet &packet) { return packet.kind == Delta; }).isEmpty());
            send(KeyRequest, {});
            const QList<Packet> more = until(key);
            QVERIFY(!more.isEmpty());
            QVERIFY2(more.size() < 15, qPrintable(QString::number(more.size())));
        }
    }

    void onlyAFrontCameraIsMirrored()
    {
        if (!withoutDevices())
            QSKIP("GStreamer lacks a plugin here");
        QImage own;
        connect(video_.get(), &VideoLink::localPicture, this, [&](const QImage &picture) { own = picture; });
        // The bars go from light to dark.
        const auto lighterAtTheLeft = [&] { return own.pixelColor(4, 20).lightness() > own.pixelColor(own.width() - 5, 20).lightness(); };
        const auto look = [&](const Shot &shot) {
            QSignalSpy opened(video_.get(), &VideoLink::opened);
            video_->open(shot, {});
            if (!opened.wait(10'000))
                return false;
            own = {};
            return QTest::qWaitFor([&] { return !own.isNull(); });
        };
        QVERIFY(look(shot("b", Camera::Back, BARS)));
        QCOMPARE(own.size(), QSize(320, 240));
        QVERIFY(lighterAtTheLeft());
        QVERIFY(look(shot("o", Camera::Other, BARS)));
        QVERIFY(lighterAtTheLeft());
        QVERIFY(look(shot("f", Camera::Front, BARS)));
        QVERIFY(!lighterAtTheLeft());
        // The turn comes before the mirror. A half one takes the left to the
        // right, and the mirror back.
        QVERIFY(look(shot("b", Camera::Back, BARS, 2)));
        QVERIFY(own.pixelColor(4, own.height() - 20).lightness() < own.pixelColor(own.width() - 5, own.height() - 20).lightness());
        QVERIFY(look(shot("b", Camera::Back, BARS, 1)));
        QCOMPARE(own.size(), QSize(240, 320));
        video_->close();
        QTRY_VERIFY(own.isNull());
    }

    void oneThatDoesNotStartGivesWayToTheOneBefore()
    {
        if (!withoutDevices())
            QSKIP("GStreamer lacks a plugin here");
        QSignalSpy opened(video_.get(), &VideoLink::opened), failed(video_.get(), &VideoLink::failed);
        const Shot good = shot("b", Camera::Back, BARS);
        video_->open(good, {});
        QTRY_COMPARE_WITH_TIMEOUT(opened.size(), 1, 10'000);
        const quint64 number = video_->open(shot("x", Camera::Front, "nosuchelement"), good);
        QTRY_COMPARE_WITH_TIMEOUT(failed.size(), 1, 10'000);
        QCOMPARE(failed[0][0].toULongLong(), number);
        QCOMPARE(failed[0][1].toBool(), true);
        sent();
        QVERIFY(!until([](const Packet &packet) { return packet.kind == Delta; }).isEmpty());

        // One that starts and gives no pictures. There is none to go back to.
        const int patience = std::exchange(Capture::patienceMs, 500);
        video_->open(shot("n", Camera::Front, "videotestsrc is-live=true ! identity drop-probability=1"), {});
        const bool told = QTest::qWaitFor([&] { return failed.size() == 2; }, 10'000);
        Capture::patienceMs = patience;
        QVERIFY(told);
        QCOMPARE(failed[1][1].toBool(), false);
        QCOMPARE(opened.size(), 1);
        QVERIFY(!until([](const Packet &packet) { return packet.kind == Paused; }).isEmpty());
    }
};

CONFLUENCE_TEST(VideoTest, "video")
#include "video.moc"
