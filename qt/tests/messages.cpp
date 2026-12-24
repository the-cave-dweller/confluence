// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Messages.h"

#include "Tests.h"
#include "Texts.h"

#include <QDateTime>
#include <QTemporaryDir>

// What is said of a message.
class MessagesTest : public QObject
{
    Q_OBJECT
    static QJsonObject waiting(const char *code, QJsonValue at = {})
    {
        return {{"id", "local-1"}, {"outgoing", true}, {"status", "pending"}, {"send", QJsonObject{{"phase", "waiting"}, {"code", code}, {"at", at}}}};
    }
    static QJsonObject words(const char *body) { return {{"id", "m"}, {"sender_name", "Ana"}, {"content", QJsonObject{{"type", "text"}, {"body", body}}}}; }

private Q_SLOTS:
    void whatAWaitingMessageWaitsFor()
    {
        constexpr qint64 now = 1'766'500'000'000;
        const auto line = [now](const QJsonObject &message) { return messages::waitText(message, now); };
        QCOMPARE(line(waiting("offline")), text("Waiting for connection"));
        QCOMPARE(line(waiting("offline", now + 5000)), text("Waiting for connection"));
        QCOMPARE(line(waiting("rate", now + 27'000)), textWith("Sends in {}", "0:27"));
        QCOMPARE(line(waiting("slow_mode", now + 61'500)), textWith("Sends in {}", "1:02"));
        // Until the daemon says that it left.
        QCOMPARE(line(waiting("rate", now - 4000)), textWith("Sends in {}", "0:00"));
        const qint64 later = now + 3'600'000;
        QCOMPARE(line(waiting("flood", later)), textWith("Sends at {}", QDateTime::fromMSecsSinceEpoch(later).toString("HH:mm")));
        QCOMPARE(line(words("sent")), "");
        QJsonObject leaving = waiting("rate", now + 5000);
        leaving["send"] = QJsonObject{{"phase", "sending"}};
        QCOMPARE(line(leaving), "");
    }

    void whatCanBeTriedAgain()
    {
        const auto failed = [](const char *id, QJsonValue send) { return QJsonObject{{"id", id}, {"outgoing", true}, {"status", "failed"}, {"send", send}}; };
        QVERIFY(messages::canRetry(failed("local-1", QJsonObject{{"phase", "failed"}, {"retry", true}}), true));
        QVERIFY(!messages::canRetry(failed("local-1", QJsonObject{{"phase", "failed"}, {"retry", true}}), false));
        QVERIFY(!messages::canRetry(failed("local-1", QJsonObject{{"phase", "failed"}, {"retry", false}}), true));
        QVERIFY(messages::canRetry(failed("local-1", {}), true));
        QVERIFY(!messages::canRetry(failed("$sent", {}), true));
    }

    void whatAQuoteShows()
    {
        const auto answer = [](const QJsonObject &reply) {
            QJsonObject out = words("yes");
            out["reply_to"] = "old";
            if (!reply.isEmpty())
                out["reply"] = reply;
            return out;
        };
        const auto of = [&](const QJsonObject &reply) { return messages::quoteOf(answer(reply), nullptr); };
        using Quote = messages::Quote;
        QCOMPARE(of({}), (Quote{"", text("Message not loaded"), "", true}));
        QCOMPARE(of({{"sender_name", "Luis"}, {"text", "The\nsea"}}), (Quote{"Luis", "The sea", "", true}));
        QCOMPARE(of({{"sender_name", "Luis"}, {"kind", "image"}}), (Quote{"Luis", text("Photo"), "", true}));
        QCOMPARE(of({{"sender_name", "Luis"}}), (Quote{"Luis", text("Message not loaded"), "", true}));
        QCOMPARE(of({{"sender_name", "Luis"}, {"text", "The sea"}, {"quote", "sea"}}), (Quote{"Luis", "sea", "", true}));
        // Neither of these is to be found here.
        QCOMPARE(of({{"gone", true}}), (Quote{"", text("Message deleted"), "", false}));
        QCOMPARE(of({{"sender_name", "Luis"}, {"text", "Hi"}, {"chat", "other"}}), (Quote{"Luis", "Hi", "", false}));
        // One that is loaded says more, and its file has to be there.
        const QJsonObject loaded = words("The sea today");
        QCOMPARE(messages::quoteOf(answer({{"text", "The sea"}}), &loaded), (Quote{"Ana", "The sea today", "", true}));
        const QTemporaryDir folder;
        QFile file(folder.filePath("p.jpg"));
        QVERIFY(file.open(QIODevice::WriteOnly));
        QJsonObject picture = words("");
        picture["content"] = QJsonObject{{"type", "media"}, {"kind", "image"}, {"path", file.fileName()}, {"thumbnail", folder.filePath("none.jpg")}};
        QCOMPARE(messages::quoteOf(answer({}), &picture), (Quote{"Ana", text("Photo"), file.fileName(), true}));
        QCOMPARE(of({{"kind", "image"}, {"thumbnail", file.fileName()}}).picture, file.fileName());
        QCOMPARE(of({{"kind", "image"}, {"thumbnail", folder.filePath("none.jpg")}}).picture, "");
    }

    void whoIsWritingOrRecording()
    {
        QCOMPARE(messages::activityText({}, {}, true), "");
        QCOMPARE(messages::activityText({"Ana"}, {}, false), text("typing…"));
        QCOMPARE(messages::activityText({"Ana"}, {}, true), textWith("{} is typing…", "Ana"));
        // What is recorded goes first.
        QCOMPARE(messages::activityText({"Ana", "Luis"}, {"Ana"}, true), textWith("{} is recording a voice message…", "Ana"));
        QCOMPARE(messages::activityText({}, {"Ana", "Luis"}, true), textWith("{} are recording voice messages…", "Ana, Luis"));
    }
};

CONFLUENCE_TEST(MessagesTest, "messages")
#include "messages.moc"
