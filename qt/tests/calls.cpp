// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Accounts.h"
#include "CallState.h"
#include "Calls.h"
#include "ChatList.h"
#include "Link.h"
#include "Peer.h"
#include "Programs.h"
#include "Settings.h"
#include "Tests.h"
#include "Texts.h"

#include <QSignalSpy>

// What a call shows and does, from its begin to its end and after it.
class CallsTest : public QObject
{
    Q_OBJECT
    struct Program {
        Link link;
        Accounts accounts{&link};
        Settings settings{&link};
        ChatList chats{&link, &accounts, &settings};
        Calls calls{&link, &accounts, &chats, &settings};
    };
    struct Toast {
        QString text;
        bool brief;
        bool operator==(const Toast &) const = default;
    };
    std::unique_ptr<Peer> peer_;
    std::unique_ptr<Program> p_;
    QList<Toast> toasts_;
    int begun_ = 0;
    // What it says to anything asked of a call, unless it is empty.
    QString refusal_;
    // Requests about calls wait for the test to answer them.
    bool slow_ = false;
    std::unique_ptr<QLocalServer> server_;

    static QJsonObject call(const char *state, const QJsonObject &more = {}, const char *id = "c1")
    {
        QJsonObject out{{"id", id}, {"account", "a"}, {"chat", "ana"}, {"peer_name", "Ana"}, {"video", false}, {"outgoing", true}, {"state", QJsonObject{{"state", state}}}};
        for (auto one = more.begin(); one != more.end(); ++one)
            out[one.key()] = *one;
        return out;
    }
    static QJsonObject ended(const char *reason, const QJsonObject &more = {})
    {
        QJsonObject out = call("ended", more);
        out["state"] = QJsonObject{{"state", "ended"}, {"reason", reason}};
        out["ended"] = reason;
        return out;
    }
    void say(const QJsonObject &call)
    {
        QSignalSpy events(&p_->link, &Link::event);
        peer_->say({{"event", "call"}, {"call", call}});
        QTRY_VERIFY(!events.isEmpty());
    }
    // What was asked of a call, in order.
    QStringList asked() const
    {
        QStringList out;
        for (const QJsonObject &one : peer_->asked("call")) {
            const QJsonObject action = one["action"].toObject();
            QString line = action["action"].toString() + QLatin1Char(' ') + action[action.contains("call") ? "call" : "chat"].toString();
            for (const char *flag : {"muted", "enabled", "video"})
                if (action.contains(QLatin1String(flag)))
                    line += action[QLatin1String(flag)].toBool() ? " on" : " off";
            out.append(line);
        }
        return out;
    }
    QString phase() const { return p_->calls.phase(); }
    // The changes of the settings that were asked for.
    QList<QJsonObject> remembered() const
    {
        QList<QJsonObject> out;
        for (const QJsonObject &one : peer_->asked("set_settings"))
            out.append(one["changes"]["calls"].toObject());
        return out;
    }
    // Begins a call with pictures, with these cameras.
    void film(const QByteArray &cameras)
    {
        standIn("gst-launch-1.0", "exec cat > /dev/null\n");
        qputenv("CONFLUENCE_CAMERAS", cameras);
        const QString path = QDir::homePath() + "/call.sock";
        QLocalServer::removeServer(path);
        server_ = std::make_unique<QLocalServer>();
        QVERIFY(server_->listen(path));
        say(call("active", {{"video", true}, {"camera_on", true}, {"video_socket", path}}));
    }

private Q_SLOTS:
    void init()
    {
        toasts_.clear();
        begun_ = 0;
        refusal_.clear();
        slow_ = false;
        peer_ = std::make_unique<Peer>();
        peer_->answer = [this](const QString &method, const QJsonObject &request) -> QJsonObject {
            if (method == "call" && !refusal_.isEmpty())
                return {{"reply", "error"}, {"message", refusal_}};
            if (method == "call" && slow_)
                return {};
            if (method == "set_settings") {
                // The groups of the calls are all that is changed here.
                QJsonObject settings = peer_->settings["settings"].toObject(), calls = settings["calls"].toObject();
                const QJsonObject changes = request["changes"]["calls"].toObject();
                for (auto one = changes.begin(); one != changes.end(); ++one)
                    calls[one.key()] = *one;
                settings["calls"] = calls;
                peer_->settings["settings"] = settings;
                return peer_->settings;
            }
            return {{"reply", "ok"}};
        };
        p_ = std::make_unique<Program>();
        connect(&p_->calls, &Calls::toast, this, [this](const QString &text, bool brief) { toasts_.append({text, brief}); });
        connect(&p_->calls, &Calls::begins, this, [this] { ++begun_; });
        QSignalSpy told(&p_->settings, &Settings::changed);
        p_->link.start();
        QVERIFY(told.wait());
    }

    void cleanup()
    {
        p_.reset();
        peer_.reset();
        server_.reset();
        Calls::saidMs = 3'000;
        calls::stuckMs = 8'000;
        Sight::replacedMs = 1'000;
        qputenv("CONFLUENCE_CAMERAS", "[]");
    }

    void aCallTheDaemonNoLongerHasIsOver()
    {
        const QJsonArray list{call("active", {}, "one")};
        QVERIFY(calls::isAmong("one", list));
        // The daemon was restarted during the call, or the call ended while it
        // was out of reach.
        QVERIFY(!calls::isAmong("one", {}));
        QVERIFY(!calls::isAmong("one", {call("ringing", {}, "two")}));
        QVERIFY(!calls::isAmong("one", {call("ended", {}, "one")}));
    }

    void aCallSaysWhyItEnded()
    {
        const QList<std::pair<const char *, QString>> texts{{"busy", text("Busy")}, {"missed", text("No answer")}, {"declined", text("Declined")}, {"connection_lost", text("Connection lost")},
            {"failed", text("The call failed")}, {"elsewhere", text("Answered on another device")}, {"no_audio", text("Could not use the microphone or the speaker")},
            {"hangup", text("Call ended")}, {"something new", text("Call ended")}, {"", text("Call ended")}};
        for (const auto &[reason, says] : texts) {
            QCOMPARE(calls::endText(ended(reason)), says);
            // A daemon that says it in one place only.
            QJsonObject once = ended(reason);
            once["ended"] = QJsonValue();
            QCOMPARE(calls::endText(once), says);
        }
        QCOMPARE(calls::endText(ended("missed", {{"outgoing", false}})), text("Missed call"));
        QCOMPARE(calls::endText(ended("missed", {{"outgoing", false}, {"video", true}})), text("Missed video call"));
    }

    void theScreenStaysAsLongAsThereIsSomethingToSay()
    {
        for (const char *reason : {"busy", "missed", "declined", "failed", "elsewhere", "no_audio"})
            QCOMPARE(calls::endOf(ended(reason)), calls::End::Passes);
        for (const char *reason : {"hangup", "something new", ""})
            QCOMPARE(calls::endOf(ended(reason)), calls::End::Gone);
        QCOMPARE(calls::endOf(ended("connection_lost")), calls::End::Stays);
        // A call of several is not placed again by one of them.
        QCOMPARE(calls::endOf(ended("connection_lost", {{"participants", QJsonArray{QJsonObject{{"id", "x"}}}}})), calls::End::Passes);
        // The user knows who declined it.
        QCOMPARE(calls::endOf(ended("declined", {{"outgoing", false}})), calls::End::Gone);
    }

    void aCallThatDoesNotBeginCanBePlacedAgain()
    {
        const QJsonObject stuck = call("connecting");
        QVERIFY(!calls::mayCallAgain(stuck, 0));
        QVERIFY(!calls::mayCallAgain(stuck, 7'999));
        QVERIFY(calls::mayCallAgain(stuck, 8'000));
        QVERIFY(calls::mayCallAgain(stuck, 60'000));
        // Nobody saw it begin to connect.
        QVERIFY(!calls::mayCallAgain(stuck, {}));
        // One that somebody else placed is theirs to place again.
        QVERIFY(!calls::mayCallAgain(call("connecting", {{"outgoing", false}}), 9'000));
        QVERIFY(!calls::mayCallAgain(call("connecting", {{"participants", QJsonArray{QJsonObject{{"id", "x"}}}}}), 9'000));
        for (const char *state : {"dialing", "active", "ended"})
            QVERIFY(!calls::mayCallAgain(call(state), 9'000));
    }

    void theLineUnderTheNameSaysHowFarItIs()
    {
        const auto of = [](const QJsonObject &call) { return calls::stateText(call, 100'000); };
        QCOMPARE(of(call("ringing")), text("Incoming call"));
        QCOMPARE(of(call("ringing", {{"video", true}})), text("Incoming video call"));
        QCOMPARE(of(call("dialing")), text("Calling…"));
        QCOMPARE(of(call("connecting")), text("Connecting…"));
        QCOMPARE(of(call("active", {{"started_ts", 58'000}})), "0:42");
        // The clock of the daemon may be ahead of this one.
        QCOMPARE(of(call("active", {{"started_ts", 100'500}})), "0:00");
        QCOMPARE(of(call("active", {{"started_ts", 58'000}, {"reconnecting", true}})), text("Reconnecting…"));
        QCOMPARE(of(ended("busy")), text("Busy"));
    }

    // It goes on ringing on the user's other devices.
    void aSecondCallIsNotDeclinedAndHasNoScreen()
    {
        say(call("ringing", {{"outgoing", false}}));
        say(call("active", {{"outgoing", false}}));
        QCOMPARE(begun_, 2);
        say(call("ringing", {{"peer_name", "Bea"}, {"outgoing", false}}, "c2"));
        say(call("ringing", {{"peer_name", "Carl"}, {"outgoing", false}}, "c3"));
        QCOMPARE(p_->calls.name(), "Ana");
        QCOMPARE(phase(), "going");
        // Nor is anything disturbed for it.
        QCOMPARE(begun_, 2);
        QCOMPARE(asked(), QStringList());
        // Its caller gave up meanwhile; the other one still waits.
        say(ended("missed", {{"id", "c2"}, {"outgoing", false}}));
        QCOMPARE(toasts_, QList<Toast>());
        say(ended("hangup"));
        QCOMPARE(p_->calls.name(), "Carl");
        QCOMPARE(phase(), "ringing");
        QCOMPARE(toasts_, QList<Toast>({{text("Call ended"), true}}));
        QCOMPARE(begun_, 3);
        p_->calls.hangUp();
        QTRY_COMPARE(asked(), QStringList("reject c3"));
    }

    // Whatever there is to say of the one before is said in passing.
    void whoWaitsHasTheScreenAsSoonAsTheFirstOneEnds()
    {
        const QJsonObject bea{{"peer_name", "Bea"}, {"outgoing", false}};
        const QList<std::pair<const char *, QString>> ends{{"connection_lost", text("Connection lost")}, {"busy", text("Busy")}};
        for (const auto &[reason, says] : ends) {
            for (const bool left : {false, true}) {
                toasts_.clear();
                say(call("active"));
                say(call("ringing", bea, "c2"));
                if (left)
                    p_->calls.leave();
                say(ended(reason));
                QCOMPARE(p_->calls.name(), "Bea");
                QCOMPARE(phase(), "ringing");
                QVERIFY(p_->calls.shown());
                QCOMPARE(toasts_, QList<Toast>({{says, false}}));
                // She gives up: nothing of her is left.
                Calls::saidMs = 50;
                say(ended("missed", {{"id", "c2"}, {"peer_name", "Bea"}, {"outgoing", false}}));
                QCOMPARE(p_->calls.status(), text("Missed call"));
                QTRY_COMPARE(phase(), "");
                QTest::qWait(100);
                QCOMPARE(phase(), "");
            }
        }
        QCOMPARE(asked(), QStringList());
    }

    // What becomes of it counts also while the screen is free for another one.
    void aCallThatWaitedDoesNotComeBack()
    {
        calls::stuckMs = 0;
        const QJsonObject bea{{"peer_name", "Bea"}, {"outgoing", false}};
        const auto beaEnds = [&](const char *reason) { return ended(reason, {{"id", "c2"}, {"peer_name", "Bea"}, {"outgoing", false}}); };
        // It gives up while the first one is placed once more, and that cannot
        // be done.
        say(call("connecting"));
        say(call("ringing", bea, "c2"));
        p_->calls.callAgain();
        QTRY_COMPARE(asked(), QStringList("hangup c1"));
        slow_ = true;
        say(ended("hangup"));
        QTRY_COMPARE(asked(), QStringList({"hangup c1", "start ana off"}));
        say(beaEnds("missed"));
        QCOMPARE(phase(), "going");
        QCOMPARE(p_->calls.name(), "Ana");
        peer_->reply(peer_->idOf("call"), {{"reply", "error"}, {"message", "not today"}});
        QTRY_COMPARE(phase(), "");
        QCOMPARE(toasts_, QList<Toast>({{text("Could not start the call"), false}}));

        // It is answered on its notification meanwhile, and then it ends.
        slow_ = false;
        say(call("connecting"));
        say(call("ringing", bea, "c2"));
        p_->calls.callAgain();
        slow_ = true;
        say(ended("hangup"));
        say(call("active", bea, "c2"));
        QCOMPARE(p_->calls.name(), "Bea");
        QCOMPARE(phase(), "going");
        say(beaEnds("hangup"));
        QCOMPARE(phase(), "");
    }

    void aCallThatEndedSaysWhyForAMoment()
    {
        Calls::saidMs = 200;
        say(call("dialing"));
        say(ended("busy"));
        QCOMPARE(phase(), "over");
        QVERIFY(p_->calls.shown());
        QVERIFY(!p_->calls.active());
        QCOMPARE(p_->calls.status(), text("Busy"));
        QVERIFY(!p_->calls.again());
        QTRY_COMPARE(phase(), "");
        QCOMPARE(toasts_, QList<Toast>());
        // The user is elsewhere: a note says it.
        say(call("active", {}, "c2"));
        p_->calls.leave();
        say(ended("failed", {{"id", "c2"}}));
        QCOMPARE(phase(), "");
        QCOMPARE(toasts_, QList<Toast>({{text("The call failed"), false}}));
        // The next one takes the place of what is said of this.
        say(call("dialing", {}, "c3"));
        say(ended("declined", {{"id", "c3"}}));
        say(call("ringing", {{"outgoing", false}}, "c4"));
        QCOMPARE(phase(), "ringing");
        QTest::qWait(300);
        QCOMPARE(phase(), "ringing");
    }

    void aLostCallCanBePlacedAgain()
    {
        Calls::saidMs = 100;
        say(call("active", {{"video", true}}));
        p_->calls.leave();
        QVERIFY(!p_->calls.shown());
        say(ended("connection_lost", {{"video", true}}));
        // Its screen comes back to say so, and stays.
        QVERIFY(p_->calls.shown());
        QVERIFY(p_->calls.again());
        QTest::qWait(250);
        QCOMPARE(phase(), "over");
        p_->calls.callAgain();
        QCOMPARE(phase(), "going");
        QCOMPARE(p_->calls.status(), text("Calling…"));
        QTRY_COMPARE(asked(), QStringList("start ana on"));
        say(call("dialing", {{"video", true}}, "c2"));
        QCOMPARE(p_->calls.status(), text("Calling…"));
        p_->calls.hangUp();
        QTRY_COMPARE(asked(), QStringList({"start ana on", "hangup c2"}));

        // It cannot be placed: that is said, and the screen goes.
        say(ended("connection_lost", {{"id", "c2"}}));
        refusal_ = "not today";
        p_->calls.callAgain();
        QTRY_COMPARE(phase(), "");
        QCOMPARE(toasts_, QList<Toast>({{text("Could not start the call"), false}}));
    }

    // The other side would go on ringing, and the screen come back.
    void aCallGivenUpWhileItIsPlacedIsEnded_data()
    {
        QTest::addColumn<bool>("answerFirst");
        QTest::newRow("the answer comes first") << true;
        QTest::newRow("news of it come first") << false;
    }
    void aCallGivenUpWhileItIsPlacedIsEnded()
    {
        QFETCH(bool, answerFirst);
        say(call("active"));
        say(ended("connection_lost"));
        slow_ = true;
        p_->calls.callAgain();
        QTRY_COMPARE(asked(), QStringList("start ana off"));
        const qint64 start = peer_->idOf("call");
        p_->calls.hangUp();
        QCOMPARE(phase(), "");
        const int begun = begun_;
        // One of somebody else has the screen all the same.
        say(call("ringing", {{"peer_name", "Bea"}, {"outgoing", false}, {"chat", "bea"}}, "c9"));
        QCOMPARE(p_->calls.name(), "Bea");
        const QStringList both{"start ana off", "hangup c2"};
        if (answerFirst) {
            peer_->reply(start, {{"reply", "call"}, {"call", "c2"}});
            QTRY_COMPARE(asked(), both);
            say(call("dialing", {}, "c2"));
        } else {
            say(call("dialing", {}, "c2"));
            QTRY_COMPARE(asked(), both);
            peer_->reply(start, {{"reply", "call"}, {"call", "c2"}});
        }
        say(call("connecting", {}, "c2"));
        say(ended("hangup", {{"id", "c2"}}));
        QCOMPARE(p_->calls.name(), "Bea");
        // It was hung up once, and nobody was told of it.
        QCOMPARE(asked(), both);
        QCOMPARE(toasts_, QList<Toast>());
        QCOMPARE(begun_, begun + 1);
        say(ended("hangup", {{"id", "c9"}, {"chat", "bea"}}));
        QCOMPARE(phase(), "");
        // The next one to the same chat is wanted.
        say(call("dialing", {}, "c3"));
        QCOMPARE(phase(), "going");
    }

    void aCallThatWasGivenUpAndNotPlacedIsForgotten()
    {
        say(call("active"));
        say(ended("connection_lost"));
        slow_ = true;
        p_->calls.callAgain();
        QTRY_COMPARE(asked().size(), 1);
        p_->calls.hangUp();
        peer_->reply(peer_->idOf("call"), {{"reply", "error"}, {"message", "not today"}});
        say(call("dialing", {{"chat", "bea"}}, "c2"));
        say(ended("hangup", {{"id", "c2"}, {"chat", "bea"}}));
        QCOMPARE(toasts_, QList<Toast>({{text("Call ended"), true}}));
        say(call("dialing", {}, "c3"));
        QCOMPARE(phase(), "going");

        // It cannot be hung up: only its screen can end it then.
        say(ended("connection_lost", {{"id", "c3"}}));
        p_->calls.callAgain();
        QTRY_COMPARE(asked().size(), 2);
        p_->calls.hangUp();
        toasts_.clear();
        say(call("dialing", {}, "c4"));
        QTRY_COMPARE(asked().size(), 3);
        QCOMPARE(phase(), "");
        peer_->reply(peer_->idOf("call"), {{"reply", "error"}, {"message", "not that one"}});
        QTRY_COMPARE(toasts_.size(), 1);
        QCOMPARE(toasts_.first().text, text("Could not end the call"));
        say(call("connecting", {}, "c4"));
        QCOMPARE(phase(), "going");
    }

    void aCallCanBeLeftWithoutHangingUp()
    {
        // One that rings is to be answered or declined first.
        say(call("ringing", {{"outgoing", false}}));
        p_->calls.leave();
        QVERIFY(p_->calls.shown());
        say(call("active", {{"outgoing", false}, {"video", true}, {"camera_on", true}}));
        p_->calls.leave();
        QVERIFY(!p_->calls.shown());
        QVERIFY(p_->calls.active());
        // Nobody is filmed in passing.
        QTRY_COMPARE(asked(), QStringList("camera c1 off"));
        say(call("active", {{"outgoing", false}, {"video", true}, {"camera_on", false}}));
        p_->calls.comeBack();
        QVERIFY(p_->calls.shown());
        QTRY_COMPARE(asked(), QStringList({"camera c1 off", "camera c1 on"}));
        // One that was off stays so.
        say(call("active", {{"outgoing", false}, {"video", true}, {"camera_on", false}}));
        p_->calls.leave();
        p_->calls.comeBack();
        QTest::qWait(50);
        QCOMPARE(asked().size(), 2);
    }

    // Nothing would be left to end the call with.
    void aWindowWithACallIsNotClosed()
    {
        QVERIFY(!p_->calls.keepsWindow());
        say(call("active"));
        QVERIFY(p_->calls.keepsWindow());
        p_->calls.leave();
        QVERIFY(p_->calls.keepsWindow());
        QVERIFY(p_->calls.shown());
        say(ended("connection_lost"));
        QVERIFY(!p_->calls.keepsWindow());
        QCOMPARE(phase(), "");
    }

    void whoItIsWithIsLookedUp()
    {
        p_->accounts.replace({QJsonObject{{"id", "a"}, {"label", "a"}, {"protocol", "matrix"}, {"state", QJsonObject{{"state", "online"}}}}});
        p_->chats.replace({QJsonObject{{"account", "a"}, {"id", "ana"}, {"name", "Ana"}, {"kind", "direct"}, {"avatar", "/tmp/ana.png"}, {"network", "whatsapp"}, {"last_ts", 1}}});
        say(call("active"));
        QCOMPARE(p_->calls.face(), "/tmp/ana.png");
        QCOMPARE(p_->calls.networkName(), "WhatsApp");
        QCOMPARE(p_->calls.networkIcon(), "confluence-whatsapp-symbolic");
        // Nobody knows the chat: there is nothing to say of it.
        say(ended("hangup"));
        say(call("active", {{"account", "b"}, {"chat", "nobody"}}, "c2"));
        QCOMPARE(p_->calls.face(), "");
        QCOMPARE(p_->calls.networkName(), "");
    }

    // With cameras made of a pattern: which one is used, and what of it is
    // remembered.
    void aFlipIsRememberedForTheNextCall()
    {
        if (!withoutDevices())
            QSKIP("GStreamer lacks a plugin here");
        film(R"([{"id": "f.1", "name": "Front Camera", "facing": "front", "source": "videotestsrc is-live=true pattern=ball"},
            {"id": "b.1", "name": "Back Camera", "facing": "back", "source": "videotestsrc is-live=true pattern=smpte"},
            {"id": "broken", "name": "Broken Camera", "facing": "back", "source": "nosuchelement"}])");
        const QJsonObject seen{{"video", true}, {"camera_on", true}, {"video_socket", server_->fullServerName()}};
        QCOMPARE(p_->calls.cameras().size(), 3);
        QVERIFY(p_->calls.canFlip());
        QCOMPARE(p_->calls.camera(), "f.1");
        QVERIFY(p_->calls.changing());
        QVERIFY(!p_->calls.mayFlip());
        QTRY_VERIFY_WITH_TIMEOUT(p_->calls.mayFlip(), 10'000);
        QVERIFY(p_->calls.seesOwn());
        const QJsonObject front{{"last_camera", "f.1"}}, back{{"last_camera", "b.1"}};
        QTRY_COMPARE(remembered(), QList<QJsonObject>({front}));

        p_->calls.flip();
        QCOMPARE(p_->calls.camera(), "b.1");
        QTRY_VERIFY_WITH_TIMEOUT(p_->calls.mayFlip(), 10'000);
        QTRY_COMPARE(remembered(), QList<QJsonObject>({front, back}));

        // One that does not start leaves the one before in use.
        p_->calls.choose("broken");
        QTRY_VERIFY_WITH_TIMEOUT(p_->calls.mayFlip(), 10'000);
        QCOMPARE(p_->calls.camera(), "b.1");
        QCOMPARE(toasts_, QList<Toast>({{text("Could not start that camera"), false}}));

        p_->calls.rotate();
        QTRY_COMPARE(remembered(), QList<QJsonObject>({front, back, {{"rotation", QJsonObject{{"b.1", 1}}}}}));
        QTRY_VERIFY_WITH_TIMEOUT(p_->calls.mayFlip(), 10'000);
        QCOMPARE(p_->calls.camera(), "b.1");

        // The next call starts with it, unless another one was chosen for that.
        say(ended("hangup"));
        QVERIFY(!p_->calls.seesOwn());
        say(call("active", seen, "c2"));
        QCOMPARE(p_->calls.camera(), "b.1");
        QTRY_VERIFY_WITH_TIMEOUT(p_->calls.seesOwn(), 10'000);
        QCOMPARE(remembered().size(), 3);
        say(ended("hangup", {{"id", "c2"}}));
        p_->settings.set("calls.camera", "f.1");
        say(call("active", seen, "c3"));
        QCOMPARE(p_->calls.camera(), "f.1");
        QTRY_VERIFY_WITH_TIMEOUT(p_->calls.seesOwn(), 10'000);
        // It was used, too, and the choice stays what it was.
        QTRY_COMPARE(remembered().size(), 5);
        QCOMPARE(remembered().last(), front);
        QCOMPARE(p_->settings.value("calls.camera").toString(), "f.1");
        // It is off as soon as the user is elsewhere.
        p_->calls.leave();
        QVERIFY(!p_->calls.seesOwn());
        QCOMPARE(p_->calls.camera(), "");
    }

    // A tap goes to the other one, and not to the broken one once more.
    void aFlipLeadsAwayFromACameraThatDoesNotStart_data()
    {
        QTest::addColumn<QByteArray>("cameras");
        QTest::newRow("they say how they face") << QByteArray(R"([{"id": "front", "name": "F", "facing": "front", "source": "nosuchelement"}, {"id": "rear", "name": "B", "facing": "back", "source": "videotestsrc is-live=true"}])");
        QTest::newRow("they do not") << QByteArray(R"([{"id": "front", "name": "F", "source": "nosuchelement"}, {"id": "rear", "name": "B", "source": "videotestsrc is-live=true"}])");
    }
    void aFlipLeadsAwayFromACameraThatDoesNotStart()
    {
        QFETCH(QByteArray, cameras);
        if (!withoutDevices())
            QSKIP("GStreamer lacks a plugin here");
        film(cameras);
        QCOMPARE(p_->calls.camera(), "front");
        QTRY_VERIFY_WITH_TIMEOUT(p_->calls.mayFlip(), 10'000);
        QVERIFY(!p_->calls.seesOwn());
        QCOMPARE(p_->calls.camera(), "");
        const QList<Toast> once{{text("Could not start that camera"), false}};
        QCOMPARE(toasts_, once);
        p_->calls.flip();
        QCOMPARE(p_->calls.camera(), "rear");
        QTRY_VERIFY_WITH_TIMEOUT(p_->calls.seesOwn(), 10'000);
        QCOMPARE(toasts_, once);
        // Only the one that gave pictures was used.
        QTRY_COMPARE(remembered(), QList<QJsonObject>({{{"last_camera", "rear"}}}));
    }

    // Another program may have taken it.
    void aCameraThatStopsIsTurnedOff()
    {
        if (!withoutDevices())
            QSKIP("GStreamer lacks a plugin here");
        Sight::replacedMs = 300;
        film(R"([{"id": "a", "name": "A", "source": "videotestsrc is-live=true num-buffers=20"}, {"id": "b", "name": "B", "source": "videotestsrc is-live=true"}])");
        QTRY_VERIFY_WITH_TIMEOUT(p_->calls.seesOwn(), 10'000);
        QTRY_VERIFY_WITH_TIMEOUT(!p_->calls.seesOwn(), 10'000);
        // The system may still tell of another one.
        QCOMPARE(toasts_, QList<Toast>());
        QCOMPARE(asked(), QStringList());
        QTRY_COMPARE(asked(), QStringList("camera c1 off"));
        QCOMPARE(toasts_, QList<Toast>({{text("Could not start that camera"), false}}));
        QJsonObject seen{{"video", true}, {"camera_on", false}, {"video_socket", server_->fullServerName()}};
        say(call("active", seen));
        QVERIFY(!p_->calls.mayFlip());

        // Turned on it is tried again. Now the user is quicker.
        Sight::replacedMs = 2'000;
        seen["camera_on"] = true;
        say(call("active", seen));
        QTRY_VERIFY_WITH_TIMEOUT(p_->calls.seesOwn(), 10'000);
        QTRY_VERIFY_WITH_TIMEOUT(!p_->calls.seesOwn(), 10'000);
        p_->calls.flip();
        QTRY_VERIFY_WITH_TIMEOUT(p_->calls.seesOwn(), 10'000);
        QTest::qWait(2'200);
        QCOMPARE(p_->calls.camera(), "b");
        QCOMPARE(asked().size(), 1);
        QCOMPARE(toasts_.size(), 1);
    }

    void withoutACameraTheUserIsToldOnce()
    {
        standIn("gst-launch-1.0", "exec cat > /dev/null\n");
        const QJsonObject seen{{"video", true}, {"camera_on", true}, {"video_socket", QDir::homePath() + "/nobody.sock"}};
        QTest::ignoreMessage(QtWarningMsg, QRegularExpression("socket"));
        say(call("active", seen));
        say(call("active", {{"video", true}, {"camera_on", true}, {"video_socket", QDir::homePath() + "/nobody.sock"}, {"muted", true}}));
        QCOMPARE(toasts_, QList<Toast>({{text("No camera found"), false}}));
        QVERIFY(!p_->calls.canFlip());
        QVERIFY(!p_->calls.seesOwn());
        QVERIFY(p_->calls.cameras().isEmpty());
    }
};

CONFLUENCE_TEST(CallsTest, "calls")
#include "calls.moc"
