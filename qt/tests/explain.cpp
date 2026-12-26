// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Explain.h"

#include "Tests.h"
#include "Texts.h"

// What the user is told of something that failed.
class ExplainTest : public QObject
{
    Q_OBJECT
    static constexpr const char *ACTION = "Could not start the call";

    // What is told of an error, without what did not happen.
    static QString of(const char *error)
    {
        const QString all = explain(error, ACTION), told = text(ACTION);
        if (!all.startsWith(told))
            return QStringLiteral("not told: ") + all;
        const QString rest = all.mid(told.size());
        return rest.startsWith(": ") ? rest.mid(2) : rest;
    }

private Q_SLOTS:
    void noConnectionIsToldInTwoWords()
    {
        for (const char *error : {
                 "no connection",
                 "No connection to the server",
                 "Connection lost",
                 "account telegram-1 is not connected",
                 "sending: account telegram-1 is not connected",
                 "The account is not connected",
                 "WhatsApp is not connected",
                 "WhatsApp is offline",
                 "Telegram is offline",
                 "The server does not answer",
                 "Telegram does not answer",
                 "The network did not answer in time",
                 "deadline has elapsed",
                 "Connection timed out (os error 110)",
                 "error sending request for url (https://example.org/)",
                 "Network is unreachable (os error 101)",
                 "No route to host (os error 113)",
                 "Connection refused (os error 111)",
                 "Connection reset by peer (os error 104)",
                 "dns error: failed to lookup address information: Name or service not known",
                 // And with what comes after them.
                 "could not load older messages: the server does not answer: error sending request",
                 "Telegram does not answer; check the network and try again: deadline has elapsed",
             }) {
            QVERIFY2(of(error) == text("no connection"), error);
            QVERIFY2(mayPass(error), error);
        }
    }

    void whatSaysMoreThanNoConnectionIsToldAsItIs()
    {
        for (const char *error : {"the call is not connected yet", "The bridge is not connected", "The proxy does not answer"}) {
            QVERIFY2(of(error) == goingOn(daemonText(error)), error);
            QVERIFY2(!mayPass(error), error);
        }
    }

    void aServiceThatIsAwayIsToldApart()
    {
        for (const char *error : {
                 "not connected to the background service",
                 "background service: Connection refused (os error 111)",
                 "the background service went away",
             })
            QVERIFY2(of(error) == text("Confluence is not running"), error);
    }

    void anAnswerOfAnotherVersionIsTold()
    {
        const char *error = "the background service gave an answer that is not understood: something_new";
        QCOMPARE(of(error), textWith("the background service gave an answer that is not understood: {}", "something_new"));
        QVERIFY(of(error) != error);
        QVERIFY(!mayPass(error));
    }

    void whatTheServiceSaysIsTheReason()
    {
        for (const char *error : {
                 "This chat does not allow that reaction",
                 "Only an administrator can do that",
                 "Only your own text messages can be edited",
                 "The sender does not allow forwarding this",
                 "You cannot send messages here",
                 "This person is in too many groups and channels",
                 "no such folder",
             }) {
            const QString said = goingOn(daemonText(error));
            QVERIFY2(said != goingOn(error), error);
            QVERIFY2(of(error) == said, error);
            QVERIFY2(!mayPass(error), error);
            // Of a longer one, what is known.
            QVERIFY2(of(QByteArray(error).append(": rpc error 400: REACTION_INVALID")) == said, error);
            QVERIFY2(of(QByteArray("starting: ").append(error)) == said, error);
        }
        // It says no more than what did not happen.
        QCOMPARE(explain(ACTION, ACTION), text(ACTION));
    }

    void anErrorNobodyKnowsIsOnlyForTheLog()
    {
        QCOMPARE(explain("rpc error 500: CALL_OCCUPY_FAILED", ACTION), text(ACTION));
        QCOMPARE(explain("", ACTION), text(ACTION));
        // It has nothing to do with the network.
        QCOMPARE(explain("the sound server does not answer", ACTION), text(ACTION));
        // It may be a refusal: nothing says that another try helps.
        QVERIFY(!mayPass("rpc error 500: CALL_OCCUPY_FAILED"));
    }

    void aSentenceGoesOnAfterAColon()
    {
        QCOMPARE(goingOn("The file is gone."), "the file is gone");
        QCOMPARE(goingOn("Telegram does not allow it"), "Telegram does not allow it");
        QCOMPARE(goingOn("WhatsApp: try again"), "WhatsApp: try again");
        QCOMPARE(goingOn("GIFs are too large"), "GIFs are too large");
        QCOMPARE(goingOn(QStringLiteral(u"Él no está")), QStringLiteral(u"él no está"));
        QCOMPARE(goingOn(""), "");
        QCOMPARE(alone(QStringLiteral(u"él no está")), QStringLiteral(u"Él no está"));
        QCOMPARE(alone("The file is gone."), "The file is gone.");
        QCOMPARE(alone(""), "");
    }
};

CONFLUENCE_TEST(ExplainTest, "explain")
#include "explain.moc"
