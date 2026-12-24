// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Tests.h"
#include "Texts.h"

// Run twice: in Spanish and in English.
class TextsTest : public QObject
{
    Q_OBJECT
    const bool spanish = qgetenv("LANG").startsWith("es");

private Q_SLOTS:
    void textsOfBothTables()
    {
        QCOMPARE(text("Reply"), spanish ? "Responder" : "Reply");
        QCOMPARE(text("Clear the text"), spanish ? "Borrar el texto" : "Clear the text");
    }

    void aTextNoTableHasStaysAsItIs()
    {
        QCOMPARE(text("There is no such text"), "There is no such text");
    }

    void whatIsFilledInIsNotLookedAt()
    {
        QCOMPARE(textWith("Replying to {}", "Ana"), spanish ? "Respondiendo a Ana" : "Replying to Ana");
        QCOMPARE(textWith("Replying to {}", "{} Reply"), spanish ? "Respondiendo a {} Reply" : "Replying to {} Reply");
        QCOMPARE(textWith("Reply", "Ana"), spanish ? "Responder" : "Reply");
    }

    void textsOfTheDaemon()
    {
        QCOMPARE(daemonText("Reply"), spanish ? "Responder" : "Reply");
        QCOMPARE(daemonText("Password (hint: my dog)"), spanish ? text("Password") + " (pista: my dog)" : "Password (hint: my dog)");
        QCOMPARE(daemonText("Something new. Entirely."), "Something new. Entirely.");
    }

    void theQmlBridge()
    {
        const Texts bridge;
        QCOMPARE(bridge.of("Reply"), text("Reply"));
        QCOMPARE(bridge.fill("Version {}", "1.2"), spanish ? "Versión 1.2" : "Version 1.2");
    }
};

CONFLUENCE_TEST(TextsTest, "texts")
#include "texts.moc"
