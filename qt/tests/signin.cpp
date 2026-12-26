// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "SignIn.h"

#include "Accounts.h"
#include "Explain.h"
#include "Link.h"
#include "Networks.h"
#include "Peer.h"
#include "Tests.h"
#include "Texts.h"

#include <QSignalSpy>

// An account being linked, from the choice of the network to the last step.
class SignInTest : public QObject
{
    Q_OBJECT
    struct Program {
        Peer peer;
        Link link;
        Accounts accounts{&link};
        SignIn signIn{&link, &accounts};
    };
    std::unique_ptr<Program> p_;
    // The id of the next one that is started. Without one, it is not answered.
    qint64 flow_ = 0;

    void says(qint64 flow, const QJsonObject &step) { p_->peer.say({{"event", "login"}, {"flow", flow}, {"step", step}}); }
    static QJsonObject asks(const char *prompt) { return {{"step", "need_input"}, {"prompt", prompt}}; }
    QString step() const { return p_->signIn.step(); }
    int asked(const char *method) const { return int(p_->peer.asked(method).size()); }
    // Starts one and waits until the daemon knows it.
    void begin(const QVariantMap &start, bool android = false)
    {
        const int before = asked("login");
        p_->signIn.begin(start, android);
        QTRY_COMPARE(asked("login"), before + 1);
    }

private Q_SLOTS:
    void init()
    {
        p_ = std::make_unique<Program>();
        flow_ = 1;
        p_->peer.answer = [this](const QString &method, const QJsonObject &) -> QJsonObject {
            if (method == "login")
                return flow_ > 0 ? QJsonObject{{"reply", "flow"}, {"flow", flow_++}} : QJsonObject();
            if (method == "telegram_api")
                return {{"reply", "flag"}, {"value", true}};
            return {{"reply", "ok"}};
        };
        QSignalSpy greeted(&p_->link, &Link::greeted);
        p_->link.start();
        QVERIFY(greeted.wait());
    }

    void cleanup()
    {
        p_.reset();
        SignIn::doneMs = 1200;
        SignIn::copiedMs = 2000;
        SignIn::tickMs = 500;
    }

    void anAnswerGoesToTheStartItBelongsTo()
    {
        // The first one is left before the daemon answers, and a second one is
        // started, which already has a step waiting.
        flow_ = 0;
        begin({{"kind", "whatsapp_qr"}});
        const qint64 first = p_->peer.idOf("login");
        begin({{"kind", "telegram_qr"}});
        const qint64 second = p_->peer.idOf("login");
        says(11, {{"step", "show_qr"}, {"data", "the second"}});
        p_->peer.reply(first, {{"reply", "flow"}, {"flow", 10}});
        // Nobody waits for that one, and the daemon is told so.
        QTRY_COMPARE(asked("login_cancel"), 1);
        QCOMPARE(p_->peer.asked("login_cancel").first()["flow"].toInt(), 10);
        QCOMPARE(step(), "working");
        p_->peer.reply(second, {{"reply", "flow"}, {"flow", 11}});
        QTRY_COMPARE(step(), "qr");
        QCOMPARE(p_->signIn.words(), "the second");
        // The page is left, and nothing is started since.
        p_->signIn.leave();
        QTRY_COMPARE(asked("login_cancel"), 2);
        says(11, {{"step", "failed"}, {"message", "gone"}});
        QTest::qWait(30);
        QCOMPARE(step(), "idle");
        QVERIFY(p_->signIn.way().isEmpty());
    }

    void anAccountIsLinkedAgainOnThePageOfItsNetwork()
    {
        const auto page = [](const char *protocol, const char *label = "a") { return networks::signInPage({{"id", "a"}, {"protocol", protocol}, {"label", label}}); };
        QCOMPARE(page("matrix"), "matrix");
        QCOMPARE(page("matrix", "@a:beeper.com"), "beeper");
        QCOMPARE(page("telegram"), "telegram");
        QCOMPARE(page("demo"), "");
        // It is also where another way is looked for, whatever was tried.
        const QList<std::pair<const char *, const char *>> starts{{"whatsapp_code", "whatsapp"}, {"telegram", "telegram"}, {"beeper", "beeper"}, {"matrix_sso", "matrix"}, {"matrix_password", "matrix"}, {"demo", ""}};
        for (const auto &[kind, network] : starts) {
            begin({{"kind", kind}});
            QCOMPARE(p_->signIn.network(), network);
        }
    }

    void theStepsSayWhereTheUserIs()
    {
        begin({{"kind", "telegram"}, {"phone", "15550142"}, {"api_id", ""}});
        // What is empty is not sent.
        QVERIFY(!p_->peer.asked("login").first()["start"].toObject().contains("api_id"));
        QCOMPARE(p_->signIn.way().size(), 3);
        QCOMPARE(p_->signIn.at(), 1);
        says(1, asks("Enter the code Telegram sent to your other devices"));
        QTRY_COMPARE(step(), "input");
        QVERIFY(p_->signIn.numeric() && !p_->signIn.secret());
        QCOMPARE(p_->signIn.words(), daemonText("Enter the code Telegram sent to your other devices"));

        // A code that is whole goes by itself, and only once.
        QVERIFY(!p_->signIn.ready(" - ") && p_->signIn.ready("1"));
        QVERIFY(!p_->signIn.typed("1234"));
        QVERIFY(p_->signIn.typed("12 345"));
        QVERIFY(!p_->signIn.typed("12 345"));
        p_->signIn.answer("12345");
        QTRY_COMPARE(asked("login_input"), 1);
        QCOMPARE(p_->peer.asked("login_input").first()["text"].toString(), "12345");
        QCOMPARE(step(), "working");
        QCOMPARE(p_->signIn.at(), 1);

        says(1, asks("Enter your two-step verification password (hint: dog)"));
        QTRY_COMPARE(p_->signIn.at(), 2);
        QVERIFY(p_->signIn.secret());
        p_->signIn.answer(" a ");
        QTRY_COMPARE(asked("login_input"), 2);
        QCOMPARE(p_->peer.asked("login_input").last()["text"].toString(), " a ");
        // Where they are done elsewhere nothing here can tell.
        begin({{"kind", "whatsapp_qr"}});
        QVERIFY(p_->signIn.way().isEmpty());
        says(2, {{"step", "show_qr"}, {"data", "payload"}});
        QTRY_COMPARE(p_->signIn.way().size(), 3);
        QCOMPARE(p_->signIn.at(), -1);
    }

    void theBrowserIsOpenedOnce()
    {
        QSignalSpy opened(&p_->signIn, &SignIn::openAddress);
        begin({{"kind", "matrix_sso"}, {"homeserver", "example.org"}});
        QCOMPARE(p_->signIn.at(), 1);
        says(1, {{"step", "open_url"}, {"url", "https://example.org/sign"}});
        QTRY_COMPARE(step(), "browser");
        QCOMPARE(opened.size(), 1);
        QCOMPARE(opened.first().first().toString(), "https://example.org/sign");
        // It is the user's turn there; what is left is to come back.
        QCOMPARE(p_->signIn.at(), 2);
    }

    void aCodeSaysHowLongItCanBeTyped()
    {
        SignIn::tickMs = 10;
        SignIn::copiedMs = 30;
        QSignalSpy copied(&p_->signIn, &SignIn::copy);
        begin({{"kind", "whatsapp_code"}, {"phone", "15550142"}});
        says(1, {{"step", "show_pair_code"}, {"code", "DEMO2468"}, {"valid_ms", 60'000}});
        QTRY_COMPARE(step(), "code");
        QCOMPARE(p_->signIn.code(), QStringList({"DEMO", "2468"}));
        QCOMPARE(p_->signIn.left(), textWith("Code valid for {}", "1:00"));
        QVERIFY(!p_->signIn.expired());
        QCOMPARE(copied.size(), 0);
        p_->signIn.copyCode();
        QCOMPARE(copied.first().first().toString(), "DEMO-2468");
        QVERIFY(p_->signIn.copied());
        QTRY_VERIFY(!p_->signIn.copied());

        // The next one is short.
        says(1, {{"step", "show_pair_code"}, {"code", "SECOND12"}, {"valid_ms", 200}});
        QTRY_COMPARE(p_->signIn.code().first(), "SECO");
        QTRY_VERIFY(p_->signIn.expired());
        QCOMPARE(p_->signIn.left(), text("The code has expired"));
        // Of one that nobody says it of, nothing is said.
        says(1, {{"step", "show_pair_code"}, {"code", "THIRD123"}});
        QTRY_COMPARE(p_->signIn.code().first(), "THIR");
        QCOMPARE(p_->signIn.left(), "");
        QVERIFY(!p_->signIn.expired());
    }

    void whatFailedCanBeTriedOnceMore()
    {
        begin({{"kind", "whatsapp_code"}, {"phone", "15550140"}});
        says(1, {{"step", "failed"}, {"message", "the server does not answer"}});
        QTRY_COMPARE(step(), "failed");
        QCOMPARE(p_->signIn.words(), alone(text("no connection")));
        QVERIFY(p_->signIn.way().isEmpty());
        QCOMPARE(p_->signIn.network(), "whatsapp");
        p_->signIn.again();
        QTRY_COMPARE(asked("login"), 2);
        QCOMPARE(p_->peer.asked("login").last(), p_->peer.asked("login").first());
        QCOMPARE(step(), "working");
        // Once the page is left nothing of it is kept: it may be a password.
        p_->signIn.leave();
        p_->signIn.again();
        QTest::qWait(30);
        QCOMPARE(asked("login"), 2);

        // Without a daemon there is nothing to wait for.
        p_->peer.leave();
        QTRY_VERIFY(!p_->link.up());
        p_->signIn.begin({{"kind", "whatsapp_qr"}});
        QCOMPARE(step(), "failed");
        QCOMPARE(p_->signIn.words(), text("Confluence is not running"));
    }

    void aFailureIsToldInTheUsersWords()
    {
        // As the daemon sends them: what went wrong, and after it whatever the
        // library it uses says of that.
        const auto known = [](const char *error) { return alone(daemonText(error)); };
        const QString none = text("no connection"), colon = QStringLiteral(": ");
        const QList<std::pair<const char *, QString>> failures{
            {"could not find a Matrix server with that address: error sending request for url (https://matrix.example.org/.well-known/matrix/client)", known("could not find a Matrix server with that address") + colon + none},
            {"could not reach Beeper: error sending request for url (https://api.example.org/user/login)", known("could not reach Beeper") + colon + none},
            {"the server does not answer: error sending request for url (https://example.org/_matrix/client/v3/login)", alone(none)},
            {"error sending request for url (https://example.org/)", alone(none)},
            {"could not sign in: [403 / M_FORBIDDEN] Invalid", known("could not sign in")},
            {"the server rejected the user name or password", known("the server rejected the user name or password")},
            {"rpc error 500: AUTH_RESTART", ""},
        };
        int flow = 0;
        for (const auto &[error, told] : failures) {
            begin({{"kind", "matrix_sso"}, {"homeserver", "example.org"}});
            QTRY_COMPARE(step(), "working");
            says(++flow, {{"step", "failed"}, {"message", error}});
            QTRY_COMPARE(step(), "failed");
            QCOMPARE(p_->signIn.words(), told);
        }
    }

    void aDaemonThatGoesAwayEndsWhatWasUnderWay()
    {
        begin({{"kind", "whatsapp_code"}, {"phone", "15550142"}});
        says(1, {{"step", "show_pair_code"}, {"code", "DEMO2468"}, {"valid_ms", 60'000}});
        QTRY_COMPARE(step(), "code");
        p_->peer.leave();
        QTRY_COMPARE(step(), "failed");
        QCOMPARE(p_->signIn.words(), text("Confluence is not running"));
        QCOMPARE(p_->signIn.left(), "");
        // The next one knows nothing of it, and it can be tried once more there.
        p_->peer.forget();
        QSignalSpy greeted(&p_->link, &Link::greeted);
        p_->peer.listen();
        QVERIFY(greeted.wait());
        says(1, {{"step", "show_qr"}, {"data", "of before"}});
        QTest::qWait(30);
        QCOMPARE(step(), "failed");
        p_->signIn.again();
        QTRY_COMPARE(asked("login"), 1);
        QCOMPARE(asked("login_cancel"), 0);
        says(2, asks("Enter the code Telegram sent to your other devices"));
        QTRY_COMPARE(step(), "input");

        // Where nothing is under way, nothing failed.
        p_->signIn.leave();
        p_->peer.leave();
        QTRY_VERIFY(!p_->link.up());
        QCOMPARE(step(), "idle");
    }

    void anAnswerNobodyWaitsForEndsIt()
    {
        const auto answer = p_->peer.answer;
        p_->peer.answer = [answer](const QString &method, const QJsonObject &request) -> QJsonObject {
            return method == "login_input" ? QJsonObject{{"reply", "error"}, {"message", "no such login"}} : answer(method, request);
        };
        begin({{"kind", "telegram"}, {"phone", "15550142"}});
        says(1, asks("Enter the code Telegram sent to your other devices"));
        QTRY_COMPARE(step(), "input");
        p_->signIn.answer("12345");
        QTRY_COMPARE(step(), "failed");
        QCOMPARE(p_->signIn.words(), alone(daemonText("no such login")));

        // Not the one that was started since.
        begin({{"kind", "telegram"}, {"phone", "15550142"}});
        says(2, asks("Enter the code Telegram sent to your other devices"));
        QTRY_COMPARE(step(), "input");
        p_->peer.answer = [answer](const QString &method, const QJsonObject &request) { return method == "login_input" ? QJsonObject() : answer(method, request); };
        p_->signIn.answer("12345");
        QTRY_COMPARE(asked("login_input"), 2);
        const qint64 late = p_->peer.idOf("login_input");
        begin({{"kind", "whatsapp_qr"}});
        p_->peer.reply(late, {{"reply", "error"}, {"message", "no such login"}});
        QTest::qWait(30);
        QCOMPARE(step(), "working");
    }

    void whoIsThereIsSaidForAMoment()
    {
        SignIn::doneMs = 50;
        QSignalSpy over(&p_->signIn, &SignIn::over);
        begin({{"kind", "beeper"}, {"email", "a@example.org"}});
        p_->peer.say({{"event", "account"}, {"account", QJsonObject{{"id", "m"}, {"protocol", "matrix"}, {"label", "@ana:beeper.com"}, {"display_name", "Ana"}, {"needs_verification", true}, {"state", QJsonObject{{"state", "online"}}}}}});
        says(1, {{"step", "done"}, {"account", "m"}});
        QTRY_COMPARE(step(), "done");
        QCOMPARE(p_->signIn.account()["name"].toString(), "Ana");
        QCOMPARE(p_->signIn.account()["address"].toString(), "@ana:beeper.com");
        QCOMPARE(over.size(), 0);
        QTRY_COMPARE(over.size(), 1);
        // Its old messages wait for a key, which is asked for once.
        QCOMPARE(p_->signIn.takeLocked(), "m");
        QCOMPARE(p_->signIn.takeLocked(), "");
        // Leaving that page takes nothing away.
        p_->signIn.leave();
        QTest::qWait(30);
        QCOMPARE(asked("login_cancel"), 0);

        // One without a name, and one that nobody told of.
        begin({{"kind", "demo"}});
        QVERIFY(p_->signIn.way().isEmpty());
        p_->peer.say({{"event", "account"}, {"account", QJsonObject{{"id", "d"}, {"protocol", "demo"}, {"label", "demo"}, {"state", QJsonObject{{"state", "online"}}}}}});
        says(2, {{"step", "done"}, {"account", "d"}});
        QTRY_COMPARE(step(), "done");
        QCOMPARE(p_->signIn.account()["name"].toString(), "demo");
        QCOMPARE(p_->signIn.account()["address"].toString(), "");
        QCOMPARE(p_->signIn.takeLocked(), "");
        begin({{"kind", "demo"}});
        says(3, {{"step", "done"}, {"account", "nobody"}});
        QTRY_COMPARE(step(), "done");
        QCOMPARE(p_->signIn.account()["name"].toString(), text("Linked"));
    }
};

CONFLUENCE_TEST(SignInTest, "signin")
#include "signin.moc"
