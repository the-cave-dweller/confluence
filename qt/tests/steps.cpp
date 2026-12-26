// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Steps.h"

#include "Tests.h"

using steps::Field;
using steps::Route;

// The steps of linking an account.
class StepsTest : public QObject
{
    Q_OBJECT
    static QJsonObject asks(const char *prompt) { return {{"step", "need_input"}, {"prompt", prompt}}; }
    static QJsonObject step(const char *name) { return {{"step", name}}; }

private Q_SLOTS:
    void eachStartHasItsSteps()
    {
        const auto of = [](const char *kind, bool android = false) { return steps::routeOf({{"kind", kind}, {"phone", "1"}}, android); };
        QCOMPARE(of("whatsapp_qr"), Route::WhatsappQr);
        QCOMPARE(of("whatsapp_code"), Route::WhatsappNumber);
        QCOMPARE(of("whatsapp_code", true), Route::WhatsappAndroid);
        QCOMPARE(of("telegram_qr"), Route::TelegramQr);
        QCOMPARE(of("telegram"), Route::TelegramNumber);
        QCOMPARE(of("beeper"), Route::Beeper);
        QCOMPARE(of("matrix_sso"), Route::MatrixBrowser);
        QCOMPARE(of("matrix_password"), Route::MatrixPassword);
        QCOMPARE(of("demo"), std::nullopt);
    }

    void theStepsOfEachRoute()
    {
        const auto last = [](Route route) { return steps::of(route).last(); };
        QCOMPARE(last(Route::WhatsappQr), "Point your phone at this code");
        QCOMPARE(last(Route::WhatsappNumber), "Type this code");
        QCOMPARE(last(Route::WhatsappAndroid), "Wait here until it is linked");
        QCOMPARE(last(Route::TelegramQr), "Point your phone at this code");
        QCOMPARE(last(Route::TelegramNumber), "If you use two-step verification, type your password");
        QCOMPARE(last(Route::Beeper), "Type your recovery key to read old messages");
        QCOMPARE(last(Route::MatrixBrowser), "Come back here");
        QCOMPARE(last(Route::MatrixPassword), "Type your user name and password");
        QCOMPARE(steps::of(Route::MatrixPassword).size(), 2);
        QCOMPARE(steps::of(Route::WhatsappQr).first(), steps::of(Route::WhatsappNumber).first());
    }

    void theStepIsTheOneThatIsAskedFor()
    {
        const QJsonObject code = asks("Enter the code Telegram sent to your other devices"), password = asks("Enter your two-step verification password (hint: dog)");
        QCOMPARE(steps::at(Route::TelegramNumber, code), 1);
        QCOMPARE(steps::at(Route::TelegramNumber, password), 2);
        QCOMPARE(steps::at(Route::Beeper, asks("Enter the code Beeper sent to your e-mail")), 1);
        QCOMPARE(steps::at(Route::MatrixBrowser, step("open_url")), 1);
        QCOMPARE(steps::at(Route::MatrixPassword, asks("Enter the address of your server")), 0);
        QCOMPARE(steps::at(Route::MatrixPassword, asks("Enter your password")), 1);
        // On the phone they are all still to be done, as far as can be told.
        QCOMPARE(steps::at(Route::WhatsappQr, step("show_qr")), std::nullopt);
        QCOMPARE(steps::at(Route::TelegramQr, password), 3);
        // While the daemon works, what was filled in is done.
        QCOMPARE(steps::at(Route::TelegramNumber, step("working")), 1);
        QCOMPARE(steps::at(Route::MatrixPassword, step("working")), 2);
        QCOMPARE(steps::at(Route::WhatsappNumber, step("working")), std::nullopt);
    }

    void aFieldTakesWhatIsAskedFor()
    {
        const auto digits = [](std::optional<int> length) { return Field{Field::Code, length}; };
        const Field words{Field::Words}, password{Field::Password};
        const QList<std::pair<const char *, Field>> cases{
            {"Enter the code Telegram sent to your other devices", digits(5)},
            {"Enter the code Beeper sent to your e-mail", digits(6)},
            {"Enter the last 4 digits of the number that has just called you", digits(4)},
            // How long these are is not told.
            {"Enter the code you got by SMS", digits({})},
            {"Enter the number that has just called you", digits({})},
            // After a mistake nothing goes by itself.
            {"That code is not right. Enter the code Telegram sent to your other devices", digits({})},
            {"That code is not valid. Enter the code Beeper sent to your e-mail", digits({})},
            {"Enter the word you got by SMS", words},
            {"Enter the phrase you got by SMS", words},
            {"Enter the address of your server", words},
            {"Enter your two-step verification password (hint: the word)", password},
            {"That password is not right. Enter your two-step verification password", password},
        };
        for (const auto &[prompt, expected] : cases)
            QVERIFY2(steps::field(prompt) == expected, prompt);
    }

    void anAnswerIsSentAsItIsWanted()
    {
        const Field code{Field::Code, 5}, unknown{Field::Code}, words{Field::Words}, password{Field::Password};
        QCOMPARE(steps::answer(code, " 123-45 "), "12345");
        QCOMPARE(steps::answer(words, " two words "), "two words");
        // A password may begin with a space.
        QCOMPARE(steps::answer(password, " a "), " a ");
        QCOMPARE(steps::answer(code, " - "), "");
        QVERIFY(steps::goesByItself(code, "12 345"));
        QVERIFY(!steps::goesByItself(code, "1234"));
        QVERIFY(!steps::goesByItself(code, "abcde"));
        QVERIFY(!steps::goesByItself(unknown, "12345"));
        QVERIFY(!steps::goesByItself(words, "12345"));
    }

    void aCodeIsReadInGroups()
    {
        QCOMPARE(steps::groups("DEMO2468"), QStringList({"DEMO", "2468"}));
        QCOMPARE(steps::groups("DEMO-2468"), QStringList({"DEMO", "2468"}));
        QCOMPARE(steps::groups("123456"), QStringList({"123", "456"}));
        QVERIFY(steps::groups("").isEmpty());
    }

    void aCountdownEndsAtZero()
    {
        QCOMPARE(steps::countdown(61), "1:01");
        QCOMPARE(steps::countdown(60), "1:00");
        QCOMPARE(steps::countdown(1), "0:01");
        QCOMPARE(steps::countdown(0), "");
        QCOMPARE(steps::left(60'000, 0), 60);
        QCOMPARE(steps::left(60'000, 100), 60);
        QCOMPARE(steps::left(60'000, 1'000), 59);
        QCOMPARE(steps::left(60'000, 59'999), 1);
        QCOMPARE(steps::left(60'000, 60'000), 0);
        QCOMPARE(steps::left(60'000, 90'000), 0);
    }
};

CONFLUENCE_TEST(StepsTest, "steps")
#include "steps.moc"
