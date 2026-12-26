// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Player.h"

#include "Accounts.h"
#include "Audio.h"
#include "Calls.h"
#include "Conversation.h"
#include "Link.h"
#include "Peer.h"
#include "Programs.h"
#include "Settings.h"
#include "Tests.h"
#include "Texts.h"
#include "Transfers.h"

#include <QSignalSpy>
#include <QTemporaryDir>
#include <QtEndian>

// The player against a daemon with voice messages. It plays files of silence
// into nothing, at the pace they have.
class PlayerTest : public QObject
{
    Q_OBJECT
    struct Program {
        Link link;
        Accounts accounts{&link};
        ChatList chats{&link, &accounts};
        Transfers transfers{&link};
        Settings settings{&link};
        Conversation chat{&link, &accounts, &chats, &transfers};
        Calls calls{&link};
        Recorder recorder{&chats, &chat, &calls};
        Player player{&link, &chat, &settings, &calls, &recorder};
    };
    std::unique_ptr<Peer> peer_;
    std::unique_ptr<Program> p_;
    std::unique_ptr<QTemporaryDir> folder_;
    QList<QJsonObject> store_; // oldest first
    // Those whose file does not come until the test says so.
    QSet<QString> late_;
    QHash<QString, QString> refused_;
    QStringList toasts_;

    Player &player() { return p_->player; }
    const PlayState &state() { return p_->player.state(); }

    static QByteArray number(auto value)
    {
        value = qToLittleEndian(value);
        return QByteArray(reinterpret_cast<const char *>(&value), sizeof value);
    }
    // A file that lasts so long.
    QString sound(const QString &name, int ms) const
    {
        const QByteArray samples(qsizetype(ms) * 16, '\0');
        const QByteArray format = number(quint16(1)) + number(quint16(1)) + number(quint32(8000)) + number(quint32(16'000)) + number(quint16(2)) + number(quint16(16));
        const QByteArray body = "WAVEfmt " + number(quint32(format.size())) + format + "data" + number(quint32(samples.size())) + samples;
        return write(name + QStringLiteral(".wav"), "RIFF" + number(quint32(body.size())) + body);
    }
    // One like those that people send: Opus in Ogg, a second to a page.
    QString opus(const QString &name, int ms) const
    {
        QByteArray out;
        quint32 at = 0;
        const auto page = [&out, &at](quint8 flags, quint64 samples, const QByteArrayList &packets) {
            QByteArray sizes, body;
            for (const QByteArray &packet : packets) {
                sizes.append(char(packet.size()));
                body.append(packet);
            }
            QByteArray all = QByteArray("OggS\0", 5) + char(flags) + number(samples) + number(quint32(1)) + number(at++) + number(quint32(0)) + char(sizes.size()) + sizes + body;
            quint32 sum = 0;
            for (const char byte : std::as_const(all)) {
                sum ^= quint32(quint8(byte)) << 24;
                for (int bit = 0; bit < 8; ++bit)
                    sum = (sum << 1) ^ (sum & 0x80000000 ? 0x04c11db7 : 0);
            }
            out.append(all.replace(22, 4, number(sum)));
        };
        page(2, 0, {"OpusHead\1\1" + number(quint16(0)) + number(quint32(48'000)) + number(quint16(0)) + '\0'});
        page(0, 0, {"OpusTags" + number(quint32(0)) + number(quint32(0))});
        // 20 ms of nothing each.
        const int all = ms / 20;
        for (int done = 0; done < all;) {
            const int some = std::min(50, all - done);
            done += some;
            page(done == all ? 4 : 0, quint64(done) * 960, QByteArrayList(some, "\xf8\xff\xfe"));
        }
        return write(name + QStringLiteral(".ogg"), out);
    }
    QString write(const QString &name, const QByteArray &bytes) const
    {
        QFile file(folder_->filePath(name));
        if (!file.open(QIODevice::WriteOnly) || file.write(bytes) != bytes.size())
            qFatal("the test cannot write");
        return file.fileName();
    }
    static QJsonObject note(const QString &id, qint64 time, const QString &path, const char *kind = "voice", bool outgoing = false)
    {
        return {{"account", "a"}, {"chat", "ana"}, {"id", id}, {"ts", time}, {"outgoing", outgoing}, {"sender_name", "Ana"}, {"played", false},
            {"content", QJsonObject{{"type", "media"}, {"kind", kind}, {"path", path.isEmpty() ? QJsonValue() : QJsonValue(path)}, {"duration_ms", 400}, {"state", "remote"}}}};
    }
    QJsonObject &stored(const QString &id)
    {
        return *std::find_if(store_.begin(), store_.end(), [&id](const QJsonObject &m) { return m["id"] == id; });
    }
    void report(const QJsonObject &message) { peer_->say({{"event", "messages"}, {"account", "a"}, {"chat", "ana"}, {"messages", QJsonArray{message}}}); }
    // The file of a message is here from now on.
    void put(const QString &id, int ms = 400)
    {
        QJsonObject &message = stored(id);
        QJsonObject content = message["content"].toObject();
        content["path"] = sound(id, ms);
        message["content"] = content;
    }
    // Which messages were asked for by a method.
    QStringList asked(const QString &method) const
    {
        QStringList out;
        for (const QJsonObject &request : peer_->asked(method))
            out.append(request["message"].toString());
        return out;
    }
    void open()
    {
        p_->chat.show({{"account", "a"}, {"id", "ana"}, {"name", "Ana"}, {"kind", "direct"}});
        QTRY_VERIFY(!p_->chat.loading());
        QCOMPARE(p_->chat.rowCount(), int(store_.size()));
    }
    void greetAs(const QStringList &features)
    {
        QSignalSpy greeted(&p_->link, &Link::greeted);
        peer_->hello["features"] = QJsonArray::fromStringList(features);
        peer_->leave();
        QTRY_VERIFY(!p_->link.up());
        peer_->listen();
        QVERIFY(greeted.wait());
        peer_->forget();
    }

private Q_SLOTS:
    void init()
    {
        folder_ = std::make_unique<QTemporaryDir>();
        store_.clear();
        late_.clear();
        refused_.clear();
        toasts_.clear();
        peer_ = std::make_unique<Peer>();
        peer_->hello["features"] = QJsonArray{"transfers", "settings", "played"};
        peer_->settings = {{"reply", "settings"}, {"settings", QJsonObject{{"playback", QJsonObject{{"speed", 100}, {"continue_next", true}}}}}, {"status", QJsonObject{}}};
        peer_->answer = [this](const QString &method, const QJsonObject &request) -> QJsonObject {
            const QString id = request["message"].toString();
            if (method == "get_messages") {
                QJsonArray out;
                for (const QJsonObject &message : store_)
                    if (request["before"].isNull() || message["ts"].toInteger() < request["before"].toInteger())
                        out.append(message);
                // Those of one time share a page.
                while (out.size() > request["limit"].toInt() && out.first()["ts"] != out.last()["ts"])
                    out.removeFirst();
                return {{"reply", "messages"}, {"messages", out}, {"more", false}};
            }
            if (method == "load_older")
                return {{"reply", "messages"}, {"messages", QJsonArray{}}, {"more", false}};
            if (method == "set_settings") {
                QJsonObject settings = peer_->settings["settings"].toObject(), playback = settings["playback"].toObject();
                const QJsonObject changed = request["changes"].toObject()["playback"].toObject();
                for (auto it = changed.begin(); it != changed.end(); ++it)
                    playback[it.key()] = it.value();
                settings["playback"] = playback;
                peer_->settings["settings"] = settings;
                return peer_->settings;
            }
            if (method == "fetch_media" && refused_.contains(id))
                return {{"reply", "error"}, {"message", refused_[id]}};
            if (method == "fetch_media" && late_.contains(id))
                return {};
            return {{"reply", "ok"}};
        };
        p_ = std::make_unique<Program>();
        connect(&p_->player, &Player::toast, this, [this](const QString &text) { toasts_.append(text); });
        QSignalSpy greeted(&p_->link, &Link::greeted);
        p_->link.start();
        QVERIFY(greeted.wait());
        QTRY_VERIFY(p_->settings.known());
    }
    void cleanup()
    {
        p_.reset();
        peer_.reset();
        folder_.reset();
    }

    void nothingIsLoadedAtFirst()
    {
        QCOMPARE(player().track(), "");
        QVERIFY(!player().playing());
        for (const auto act : {&Player::toggle, &Player::pause, &Player::resume, &Player::stop, &Player::next, &Player::previous})
            (player().*act)();
        player().seek(0.5);
        player().seekTo(10);
        player().play("nobody");
        QCOMPARE(player().track(), "");
        QCOMPARE(player().times(), "0:00 / 0:00");
    }

    void aVoiceMessageThatEndsIsFollowedByTheNext()
    {
        store_ = {note("v0", 1, sound("v0", 400)), note("v1", 2, sound("v1", 400)), note("s", 3, sound("s", 400), "audio"), note("v2", 4, sound("v2", 400), "voice", true)};
        open();
        QStringList played;
        connect(&player(), &Player::changed, this, [&] {
            if (player().playing() && (played.isEmpty() || played.last() != player().message()))
                played.append(player().message());
        });
        player().play("v1");
        QVERIFY(player().playing());
        QCOMPARE(player().title(), "Ana · " + text("Voice message"));
        QVERIFY(state().more);
        QTRY_COMPARE(player().message(), "v2");
        QCOMPARE(player().title(), text("You") + " · " + text("Voice message"));
        QVERIFY(!state().more);
        // After the last one nothing is loaded.
        QTRY_COMPARE(player().track(), "");
        QCOMPARE(played, QStringList({"v1", "v2"}));
        // Each is in use, and the one that came in is listened to.
        QCOMPARE(asked("fetch_media"), QStringList({"v1", "v2"}));
        QCOMPARE(asked("mark_played"), QStringList({"v1"}));
        QCOMPARE(toasts_, QStringList());
    }

    void withoutGoingOnItEndsThere()
    {
        store_ = {note("v1", 1, sound("v1", 200)), note("v2", 2, sound("v2", 1000)), note("s", 3, sound("s", 200), "audio"), note("v3", 4, sound("v3", 200))};
        open();
        // An audio file never goes on.
        player().play("s");
        QTRY_COMPARE(player().track(), "");
        QCOMPARE(asked("mark_played"), QStringList({"s"}));
        p_->settings.set("playback.continue_next", false);
        QTRY_VERIFY(!p_->settings.value("playback.continue_next").toBool());
        player().play("v1");
        QTRY_COMPARE(player().track(), "");
        QCOMPARE(asked("fetch_media"), QStringList({"s", "v1"}));
        // That holds while the daemon, which keeps it, is away.
        player().play("v2");
        QTRY_VERIFY(player().position() > 0);
        peer_->leave();
        QTRY_VERIFY(!p_->settings.known());
        QCOMPARE(player().message(), "v2");
        QVERIFY(state().more);
        QTRY_VERIFY(player().message() != "v2");
        QCOMPARE(player().track(), "");
    }

    void markPlayedOnce()
    {
        store_ = {note("v", 1, sound("v", 600)), note("own", 2, sound("own", 300), "voice", true)};
        open();
        player().play("v");
        QTRY_COMPARE(asked("mark_played"), QStringList({"v"}));
        player().pause();
        player().resume();
        player().seek(0);
        // The daemon has not heard of it yet, or says so again.
        report(stored("v"));
        QTRY_COMPARE(player().track(), "");
        QCOMPARE(asked("mark_played"), QStringList({"v"}));
        QCOMPARE(asked("fetch_media"), QStringList({"v", "own"}));
        // Known to be listened to.
        stored("v")["played"] = true;
        report(stored("v"));
        const auto unheard = [this] { return p_->chat.index(1).data(Conversation::UnheardRole).toBool(); };
        QTRY_VERIFY(!unheard());
        player().play("v");
        QTRY_VERIFY(player().position() > 0);
        QCOMPARE(asked("mark_played").size(), 1);
    }

    void anOlderDaemonHearsNothingOfIt()
    {
        greetAs({});
        store_ = {note("v", 1, sound("v", 200))};
        open();
        QVERIFY(!p_->chat.index(0).data(Conversation::UnheardRole).toBool());
        player().play("v");
        player().cycleSpeed();
        QCOMPARE(player().speedText(), speed::label(150, decimalMark()));
        QTRY_COMPARE(player().track(), "");
        for (const char *method : {"fetch_media", "mark_played", "set_settings"})
            QCOMPARE(asked(method).size(), 0);
        QCOMPARE(toasts_, QStringList());
    }

    // Pausing and seeking.
    void theStateSaysHowFarItIs()
    {
        store_ = {note("v", 1, sound("v", 3000))};
        open();
        // From the middle, as when its bars are tapped.
        player().play("v", 0.5);
        QCOMPARE(player().times(), "0:00 / 0:00");
        QTRY_VERIFY(player().fraction() > 0.5);
        QCOMPARE(state().length, 3000);
        QVERIFY(player().times().startsWith("0:01 / 0:03"));
        player().pause();
        const qint64 at = player().position();
        QVERIFY(at >= 1500 && at < 2500);
        QTest::qWait(250);
        QCOMPARE(player().position(), at);
        // It stays paused where it is put.
        QSignalSpy jumped(&player(), &Player::jumped);
        player().seek(0.2, true);
        player().seek(0.25, true);
        QCOMPARE(player().fraction(), 0.25);
        QCOMPARE(jumped.size(), 0);
        player().seek(0.3);
        QCOMPARE(jumped.size(), 1);
        QVERIFY(!player().playing());
        QTRY_VERIFY(std::abs(player().position() - 900) <= 50);
        player().toggle();
        QTRY_VERIFY(player().position() > 950);
        QCOMPARE(player().message(), "v");
        // Beyond its end it is over.
        player().seekTo(5000);
        QCOMPARE(player().track(), "");
    }

    // However long a finger stays at the edge, or anywhere else.
    void itDoesNotEndUnderAFinger()
    {
        store_ = {note("v1", 1, sound("v1", 2000)), note("v2", 2, sound("v2", 5000))};
        open();
        player().play("v1");
        QTRY_VERIFY(player().position() > 0);
        player().seek(1, true);
        QTest::qWait(700);
        QCOMPARE(player().message(), "v1");
        QCOMPARE(player().fraction(), 1.0);
        QVERIFY(player().playing());
        // The sound came to its end meanwhile, and is heard again.
        player().seek(0.75, true);
        QTest::qWait(900);
        QCOMPARE(player().message(), "v1");
        QCOMPARE(player().fraction(), 0.75);
        player().seek(0.2);
        QTRY_VERIFY(player().position() > 600);
        QCOMPARE(player().message(), "v1");
        QVERIFY(player().position() < 2000);
        QCOMPARE(asked("mark_played"), QStringList({"v1"}));
        // Nor when the finger is there before the file is open.
        player().play("v1");
        player().seek(0.9, true);
        player().seek(1, true);
        QTest::qWait(500);
        QCOMPARE(player().message(), "v1");
        // Let go at the edge, it is over.
        player().seek(1);
        QTRY_COMPARE(player().message(), "v2");
        QTRY_COMPARE(asked("mark_played").last(), "v2");
    }

    // The very end, too, is a place to go to.
    void itEndsFromWhereverItIsPut()
    {
        store_ = {note("v1", 1, sound("v1", 1200)), note("v2", 2, sound("v2", 1200)), note("v3", 3, sound("v3", 5000))};
        open();
        player().play("v1", 1);
        QTRY_COMPARE(player().message(), "v2");
        QTRY_VERIFY(player().position() > 0);
        player().pause();
        for (const qreal part : {0.6, 0.95, 1.0}) {
            player().seek(part);
            QCOMPARE(player().fraction(), part);
            QTest::qWait(200);
            QCOMPARE(player().message(), "v2");
            QVERIFY(!player().playing());
            QVERIFY(std::abs(player().position() - std::min(1200 * part, 1100.0)) <= 30);
        }
        player().resume();
        QTRY_COMPARE(player().message(), "v3");
        QTRY_VERIFY(player().position() > 0);
        player().seekTo(5000);
        QTRY_COMPARE(player().track(), "");
        QCOMPARE(toasts_, QStringList());
        QCOMPARE(asked("mark_played"), QStringList({"v1", "v2", "v3"}));
    }

    // A player that has read such a file to its end says that it is over as
    // soon as it is put into the last page.
    void theLastSecondIsHeardToo()
    {
        store_ = {note("v1", 1, opus("v1", 2500)), note("v2", 2, opus("v2", 2500))};
        open();
        player().play("v1");
        QTRY_VERIFY(player().position() > 100);
        QCOMPARE(state().length, 2500);
        QElapsedTimer clock;
        clock.start();
        player().seek(0.84);
        QTRY_VERIFY(player().position() > 2150);
        QCOMPARE(player().message(), "v1");
        QTRY_COMPARE(player().message(), "v2");
        QVERIFY2(clock.elapsed() >= 300, QByteArray::number(clock.elapsed()));
        QCOMPARE(asked("fetch_media"), QStringList({"v1", "v2"}));
        // Its file is gone, and it plays on as far as it can.
        QTRY_VERIFY(player().position() > 100);
        QVERIFY(QFile::remove(folder_->filePath("v2.ogg")));
        player().seek(0.84);
        QTRY_COMPARE(player().track(), "");
        QCOMPARE(player().broken(), QStringList());
        QCOMPARE(toasts_, QStringList());
    }

    // The system takes the finger for a gesture of its own.
    void aFingerThatIsTakenAwayLetsGo()
    {
        store_ = {note("v1", 1, sound("v1", 2000)), note("v2", 2, sound("v2", 5000))};
        open();
        QSignalSpy jumped(&player(), &Player::jumped);
        player().letGo();
        player().play("v1");
        QTRY_VERIFY(player().position() > 0);
        player().letGo();
        QCOMPARE(jumped.size(), 0);
        player().seek(0.3, true);
        player().seek(0.4, true);
        player().letGo();
        QCOMPARE(jumped.size(), 1);
        QVERIFY(player().position() >= 750);
        QTRY_VERIFY(player().position() > 900);
        QCOMPARE(player().message(), "v1");
        player().next();
        QTRY_VERIFY(player().position() > 0);
        // A paused one stays so.
        player().pause();
        player().seek(0.5, true);
        player().letGo();
        QTest::qWait(150);
        QVERIFY(!player().playing());
        QTRY_VERIFY(std::abs(player().position() - 2500) <= 50);
    }

    void speedIsKeptAndHoldsForTheNextOne()
    {
        store_ = {note("v1", 1, sound("v1", 800)), note("v2", 2, sound("v2", 800))};
        open();
        player().cycleSpeed();
        player().cycleSpeed();
        QCOMPARE(player().speedText(), "2×");
        QTRY_COMPARE(peer_->asked("set_settings").size(), 2);
        QCOMPARE(peer_->asked("set_settings").last()["changes"], QJsonValue(QJsonObject{{"playback", QJsonObject{{"speed", 200}}}}));
        QTRY_COMPARE(p_->settings.value("playback.speed").toInt(), 200);
        QElapsedTimer clock;
        clock.start();
        player().play("v1");
        QTRY_COMPARE(player().track(), "");
        QVERIFY2(clock.elapsed() >= 700 && clock.elapsed() < 1500, QByteArray::number(clock.elapsed()));
        // The other interface chose another one.
        peer_->say({{"event", "settings"}, {"settings", QJsonObject{{"playback", QJsonObject{{"speed", 150}}}}}, {"status", QJsonObject{}}});
        QTRY_COMPARE(state().speed, 150);
        player().chooseSpeed(110);
        QCOMPARE(state().speed, 100);
    }

    // It is fetched, and plays by itself when it comes.
    void oneThatIsNotHereIsFetchedFirst_data()
    {
        QTest::addColumn<bool>("told");
        QTest::newRow("the message says it first") << true;
        QTest::newRow("the answer comes first") << false;
    }
    void oneThatIsNotHereIsFetchedFirst()
    {
        QFETCH(const bool, told);
        late_ = {"v"};
        store_ = {note("before", 1, {}), note("v", 1, {}), note("after", 1, {})};
        open();
        player().play("v", 0.5);
        QCOMPARE(player().track(), "");
        QCOMPARE(p_->chat.index(1).data(Conversation::ViewRole).toString(), "waiting");
        QTRY_COMPARE(peer_->asked("fetch_media").size(), 1);
        const qint64 id = peer_->idOf("fetch_media");
        put("v", 1000);
        if (told) {
            report(stored("v"));
            QTRY_VERIFY(p_->chat.index(1).data(Conversation::ViewRole).toString() != "waiting");
        }
        QCOMPARE(player().track(), "");
        peer_->reply(id, {{"reply", "ok"}});
        QTRY_VERIFY(player().playing());
        QCOMPARE(player().message(), "v");
        QTRY_VERIFY(player().position() > 500);
        QCOMPARE(toasts_, QStringList());
    }

    void itDoesNotPlayWhenTheUserWentOnToSomethingElse_data()
    {
        QTest::addColumn<int>("other");
        QTest::newRow("another one") << 0;
        QTest::newRow("a pause") << 1;
        QTest::newRow("the end") << 2;
    }
    void itDoesNotPlayWhenTheUserWentOnToSomethingElse()
    {
        QFETCH(const int, other);
        late_ = {"v"};
        store_ = {note("v", 1, {}), note("w", 2, sound("w", 3000))};
        open();
        player().play("w");
        QTRY_VERIFY(player().position() > 0);
        player().play("v");
        // What plays goes on until the other one comes.
        QCOMPARE(player().message(), "w");
        QTRY_COMPARE(asked("fetch_media"), QStringList({"w", "v"}));
        const qint64 id = peer_->idOf("fetch_media");
        if (other == 0)
            player().play("w");
        else if (other == 1)
            player().pause();
        else
            player().stop();
        put("v");
        report(stored("v"));
        peer_->reply(id, {{"reply", "ok"}});
        QTest::qWait(200);
        QCOMPARE(player().message(), other == 2 ? "" : "w");
        QCOMPARE(player().playing(), other == 0);
    }

    void whyItDidNotCome()
    {
        store_ = {note("x", 1, {}), note("gone", 2, {}), note("off", 3, {}), note("empty", 4, {})};
        refused_ = {{"x", "Could not download"}, {"gone", "The file is no longer on the server"}, {"off", "Cancelled"}};
        open();
        for (const QJsonObject &message : std::as_const(store_)) {
            player().play(message["id"].toString());
            QTRY_COMPARE(player().track(), "");
            QTest::qWait(50);
        }
        // Its message says of the second that it is gone, and the user stopped
        // the third. The last one was fetched, says the daemon, but where is it?
        QCOMPARE(toasts_, QStringList({text("Could not download"), text("Could not download")}));
        QCOMPARE(player().broken(), QStringList());
    }

    // The player waits for the next one, and goes past it when it fails.
    void queueSkipsANoteThatFailed()
    {
        refused_ = {{"v2", "Could not download"}};
        late_ = {"v3"};
        store_ = {note("v1", 1, sound("v1", 200)), note("v2", 2, {}), note("v3", 3, {}), note("v4", 4, sound("v4", 200))};
        open();
        player().play("v1");
        QTRY_COMPARE(player().message(), "v3");
        QVERIFY(player().waiting() && player().playing());
        QCOMPARE(player().times(), text("Downloading…"));
        QCOMPARE(player().fraction(), 0.0);
        // Neither has anybody listened to it yet, nor is there a place in it.
        player().seek(0.5);
        QCOMPARE(asked("mark_played"), QStringList({"v1"}));
        // One that is paused while it comes stands ready.
        player().pause();
        QTRY_COMPARE(asked("fetch_media"), QStringList({"v1", "v2", "v3"}));
        put("v3");
        peer_->reply(peer_->idOf("fetch_media"), {{"reply", "ok"}});
        QTRY_VERIFY(!player().waiting());
        QTest::qWait(150);
        QVERIFY(!player().playing());
        QCOMPARE(player().message(), "v3");
        QCOMPARE(player().position(), 0);
        QCOMPARE(asked("mark_played"), QStringList({"v1"}));
        player().resume();
        QTRY_COMPARE(asked("mark_played"), QStringList({"v1", "v3"}));
        QTRY_COMPARE(player().message(), "v4");
        QTRY_COMPARE(player().track(), "");
        QCOMPARE(toasts_, QStringList());
    }

    void theQueueGoesOnWithoutTheDaemon()
    {
        late_ = {"v2"};
        store_ = {note("v1", 1, sound("v1", 200)), note("v2", 2, {}), note("v3", 3, sound("v3", 300))};
        open();
        player().play("v1");
        QTRY_VERIFY(player().waiting());
        peer_->leave();
        QTRY_COMPARE(player().message(), "v3");
        QTRY_COMPARE(player().track(), "");
    }

    void whatArrivesMeanwhileIsPlayedToo()
    {
        store_ = {note("v1", 1, sound("v1", 700)), note("v2", 2, sound("v2", 200))};
        open();
        player().play("v1");
        // Also after its conversation was left.
        p_->chat.close();
        report(note("v3", 3, sound("v3", 200)));
        peer_->say({{"event", "message_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", "v2"}});
        QTRY_COMPARE(player().message(), "v3");
        QTRY_COMPARE(player().track(), "");
        QCOMPARE(asked("mark_played"), QStringList({"v1", "v3"}));
    }

    // The file is open: it can still be read.
    void aFileDeletedWhileItPlaysIsPlayedToItsEnd()
    {
        store_ = {note("v", 1, sound("v", 700))};
        open();
        player().play("v");
        QTRY_VERIFY(player().position() > 0);
        player().pause();
        QVERIFY(QFile::remove(folder_->filePath("v.wav")));
        report(note("v", 1, {}));
        QTest::qWait(50);
        QCOMPARE(player().message(), "v");
        player().resume();
        QTRY_COMPARE(player().track(), "");
        QCOMPARE(player().broken(), QStringList());
    }

    void oneThatCannotBePlayed()
    {
        store_ = {note("v1", 1, write("v1.ogg", "words\n")), note("v2", 2, write("v2.ogg", QByteArray())), note("v3", 3, sound("v3", 300))};
        open();
        player().play("v1");
        QTRY_COMPARE_WITH_TIMEOUT(player().message(), "v3", 10'000);
        // Said once, and the messages show which.
        QCOMPARE(toasts_, QStringList({text("Could not play the audio")}));
        QCOMPARE(player().broken(), QStringList({"a\nana\nv1", "a\nana\nv2"}));
        // Nobody listened to them.
        QCOMPARE(asked("mark_played"), QStringList({"v3"}));
        // Trying again clears the mark until it fails again.
        QTRY_COMPARE(player().track(), "");
        sound("v1", 300);
        QVERIFY(QFile::remove(folder_->filePath("v1.ogg")) && QFile::rename(folder_->filePath("v1.wav"), folder_->filePath("v1.ogg")));
        player().play("v1");
        QCOMPARE(player().broken(), QStringList({"a\nana\nv2"}));
        QTRY_VERIFY(player().position() > 0);
    }

    // What plays goes on, and what follows it, in a chat with another id.
    void itGoesOnInARenamedChat_data()
    {
        QTest::addColumn<bool>("before");
        QTest::newRow("a download ends before the daemon tells of it") << true;
        QTest::newRow("it ends after that") << false;
    }
    void itGoesOnInARenamedChat()
    {
        QFETCH(const bool, before);
        greetAs({"transfers", "settings", "played", "identity"});
        store_ = {note("bad", 1, write("bad.ogg", "words\n")), note("v1", 2, sound("v1", 700)), note("v2", 3, ""), note("v3", 4, sound("v3", 5000))};
        late_ = {"v2"};
        open();
        player().play("bad");
        QTRY_COMPARE_WITH_TIMEOUT(player().message(), "v1", 10'000);
        QTRY_VERIFY(player().position() > 0);
        QSignalSpy jumped(&player(), &Player::jumped);
        for (QJsonObject &one : store_)
            one["chat"] = "otto";
        peer_->say({{"event", "chat_renamed"}, {"account", "a"}, {"old", "ana"}, {"chat", QJsonObject{{"account", "a"}, {"id", "otto"}, {"name", "Otto"}, {"kind", "direct"}}}});
        QTRY_COMPARE(player().track(), "a\notto\nv1");
        QVERIFY(player().playing());
        QCOMPARE(player().broken(), QStringList{"a\notto\nbad"});
        QTRY_COMPARE(player().message(), "v2");
        QVERIFY(player().waiting());
        QTRY_VERIFY(asked("fetch_media").contains("v2"));
        QCOMPARE(peer_->asked("fetch_media").last()["chat"].toString(), "otto");
        // Once more, as its file is on the way: the daemon ends that, and it
        // is asked for again.
        const qint64 first = peer_->idOf("fetch_media");
        const QJsonObject ended{{"reply", "error"}, {"message", "Cancelled"}};
        if (before) {
            peer_->reply(first, ended);
            QTest::qWait(50);
            QVERIFY(player().waiting());
        }
        peer_->forget();
        for (QJsonObject &one : store_)
            one["chat"] = "olaf";
        peer_->say({{"event", "chat_renamed"}, {"account", "a"}, {"old", "otto"}, {"chat", QJsonObject{{"account", "a"}, {"id", "olaf"}, {"name", "Otto"}, {"kind", "direct"}}}});
        QTRY_COMPARE(player().track(), "a\nolaf\nv2");
        if (!before)
            peer_->reply(first, ended);
        QTRY_VERIFY(asked("fetch_media").contains("v2"));
        QCOMPARE(peer_->asked("fetch_media").last()["chat"].toString(), "olaf");
        put("v2", 300);
        peer_->reply(peer_->idOf("fetch_media"), {{"reply", "ok"}});
        QTRY_COMPARE(player().message(), "v3");
        QCOMPARE(player().chat(), "olaf");
        QCOMPARE(jumped.size(), 0);
        player().previous();
        QCOMPARE(player().track(), "a\nolaf\nv2");
    }

    void backToTheStartOrToTheOneBefore()
    {
        store_ = {note("v1", 1, sound("v1", 5000)), note("v2", 2, sound("v2", 5000))};
        open();
        player().play("v1");
        QTRY_VERIFY(player().position() > 0);
        player().next();
        QCOMPARE(player().message(), "v2");
        QVERIFY(!state().more);
        player().previous();
        QCOMPARE(player().message(), "v1");
        QVERIFY(state().more);
        player().next();
        player().seek(0.8);
        QTRY_VERIFY(player().position() >= 4000);
        player().previous();
        QCOMPARE(player().message(), "v2");
        QTRY_VERIFY(player().position() < 1000);
        player().next();
        QCOMPARE(player().track(), "");
    }

    void aCallAndARecordingPauseIt()
    {
        if (!withATone())
            QSKIP("GStreamer has not what a recording takes");
        store_ = {note("v", 1, sound("v", 5000))};
        open();
        player().play("v");
        QTRY_VERIFY(player().position() > 0);
        const auto call = [this](const char *state) {
            peer_->say({{"event", "call"}, {"call", QJsonObject{{"id", "c"}, {"account", "a"}, {"chat", "bea"}, {"state", QJsonObject{{"state", state}}}}}});
        };
        call("ringing");
        QTRY_VERIFY(!player().playing());
        // So does one that is answered. It stays so when the call is over, and
        // one that goes on does not hold back what the user wants to hear.
        player().resume();
        QVERIFY(player().playing());
        call("active");
        QTRY_VERIFY(!player().playing());
        player().resume();
        QSignalSpy told(&p_->calls, &Calls::changed);
        call("active");
        QTRY_VERIFY(!told.isEmpty());
        QVERIFY(player().playing());
        call("ended");
        QTRY_VERIFY(!p_->calls.active());
        QVERIFY(player().playing());
        p_->recorder.start();
        QVERIFY(p_->recorder.active());
        QVERIFY(!player().playing());
        p_->recorder.discard();
        QVERIFY(!player().playing());
        QCOMPARE(player().message(), "v");
    }

    // In the one player there is, and as what it is: no message.
    void nothingFollowsARecordingThatIsHeardBeforeItIsSent()
    {
        store_ = {note("v1", 1, sound("v1", 400)), note("v2", 2, sound("v2", 400))};
        open();
        const QString path = opus("take", 700);
        p_->recorder.giveBack("a", "ana", {{"kind", "voice"}, {"path", path}, {"duration_ms", 700}, {"waveform", QJsonArray{1, 2}}});
        QVERIFY(p_->recorder.kept());
        player().listen();
        QVERIFY(player().take() && player().playing());
        QCOMPARE(player().track(), "");
        QCOMPARE(player().message(), "");
        // Whoever holds the keys of the media is not told of it.
        QVERIFY(!player().told().track);
        QTRY_VERIFY(player().position() > 0);
        QTRY_VERIFY(!player().playing());
        QVERIFY(!player().take() || player().position() == 0);
        QTest::qWait(100);
        QCOMPARE(player().track(), "");
        QCOMPARE(peer_->asked("mark_played").size(), 0);

        // From a part of it, until it is sent.
        player().listen(0.5);
        QTRY_VERIFY(player().position() >= 300);
        p_->recorder.send();
        QVERIFY(!player().take() && !player().playing());
        // One that is played takes its place.
        p_->recorder.giveBack("a", "ana", {{"kind", "voice"}, {"path", path}, {"duration_ms", 700}});
        player().listen();
        QVERIFY(player().take());
        player().play("v2");
        QVERIFY(!player().take());
        QCOMPARE(player().message(), "v2");
    }

    void theBarSaysThatItWaits()
    {
        PlayState state;
        state.position = 3000;
        state.length = 7000;
        QCOMPARE(state.times(), "0:03 / 0:07");
        state.waiting = true;
        QCOMPARE(state.times(), text("Downloading…"));
    }

    void theBarNamesTheSenderAndWhatItIs()
    {
        PlayState state;
        QCOMPARE(state.title(), "");
        state.track = Track();
        state.track->who = "Ana";
        state.track->file = "voice.ogg";
        QCOMPARE(state.title(), "Ana · " + text("Voice message"));
        state.track->voice = false;
        state.track->file = "Tone.wav";
        QCOMPARE(state.title(), "Ana · Tone.wav");
        state.track->who.clear();
        QCOMPARE(state.title(), "Tone.wav");
    }
};

CONFLUENCE_TEST(PlayerTest, "player")
#include "player.moc"
