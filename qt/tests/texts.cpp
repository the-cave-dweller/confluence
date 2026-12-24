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

    void fill2FillsBothPlacesInOrder()
    {
        QCOMPARE(textWith2("{} of {}", "45 %", "1.2 MB"), spanish ? "45 % de 1.2 MB" : "45 % of 1.2 MB");
        QCOMPARE(textWith2("{} of {}", "{}", "b"), spanish ? "{} de b" : "{} of b");
        QCOMPARE(textWith2("Reply", "a", "b"), text("Reply"));
    }

    void textsOfTheDaemon()
    {
        QCOMPARE(daemonText("Reply"), spanish ? "Responder" : "Reply");
        QCOMPARE(daemonText("Password (hint: my dog)"), spanish ? text("Password") + " (pista: my dog)" : "Password (hint: my dog)");
        QCOMPARE(daemonText("Something new. Entirely."), "Something new. Entirely.");
    }

    // As far as the table knows them. What someone wrote in them stays.
    void textsOfTheDaemonByRule_data()
    {
        QTest::addColumn<QString>("english");
        QTest::addColumn<QString>("expected");
        const auto row = [](const char *english, const char *expected) { QTest::newRow(english) << QString::fromUtf8(english) << QString::fromUtf8(expected); };
        row("Looking for the server…", "Buscando el servidor…");
        row("Waiting for this message", "A la espera de este mensaje");
        row("the server rejected the user name or password", "el servidor rechazó el usuario o la contraseña");
        // An entry with a place to fill in: the title of a poll stays, even
        // when it is a known text itself.
        row("Poll: Lunch?", "Encuesta: Lunch?");
        row("Poll: Location", "Encuesta: Location");
        row("Poll: untitled", "Encuesta: sin título");
        row("Enter the code sent to a***@b.c", "Escribe el código enviado a a***@b.c");
        row("account telegram-2 is not connected", "la cuenta telegram-2 no está conectada");
        row("Telegram asks to wait 1 seconds before trying again", "Telegram pide esperar 1 segundo antes de volver a intentarlo");
        row("Telegram asks to wait 9 seconds before trying again", "Telegram pide esperar 9 segundos antes de volver a intentarlo");
        // The first line, and under it what came with the message.
        row("Paid media\nSticker\nPoll", "Contenido de pago\nSticker\nPoll");
        row("Poll: Lunch?\nSticker", "Encuesta: Lunch?\nSticker");
        row("Sold out\nPaid media", "Sold out\nPaid media");
        // The hint someone set for a password.
        row("That password is not right. Enter your two-step verification password (hint: Poll: Call)",
            "Esa contraseña no es correcta. Escribe tu contraseña de verificación en dos pasos (pista: Poll: Call)");
        row("Something new (hint: Poll)", "Something new (hint: Poll)");
        // An error and its causes.
        row("could not sign in: the server does not answer: error sending request", "no se pudo iniciar sesión: el servidor no responde: error sending request");
        row("Telegram does not answer; check the network and try again: deadline has elapsed",
            "Telegram no responde; revisa la red y vuelve a intentarlo: se agotó el tiempo de espera");
        row("WhatsApp did not link this device: update WhatsApp on the phone and try again",
            "WhatsApp no vinculó este dispositivo: actualiza WhatsApp en el teléfono y vuelve a intentarlo");
        row("this person cannot be written to: one of you blocked the other: rpc error 400",
            "no se puede escribir a esta persona: uno de los dos bloqueó al otro: rpc error 400");
        row("Telegram asks to wait 67 minutes before trying again: rpc error 420: FLOOD_WAIT",
            "Telegram pide esperar 67 minutos antes de volver a intentarlo: rpc error 420: FLOOD_WAIT");
        // Several sentences in a row.
        row("That code is not right. Enter the code you got by SMS", "Ese código no es correcto. Escribe el código que te llegó por SMS");
        row("That code has expired and another one is on its way. Enter the last 4 digits of the number that has just called you",
            "Ese código caducó y ya va otro en camino. Escribe los últimos 4 dígitos del número que te acaba de llamar");
        // A length of time in it is translated, too, but not a name that
        // looks like one or like a number of something.
        row("The network asks to wait 5 minutes", "La red pide esperar 5 minutos");
        row("Telegram asks to wait 1 hour before trying again", "Telegram pide esperar 1 hora antes de volver a intentarlo");
        row("Poll: 5 minutes", "Encuesta: 5 minutes");
        row("my old files", "my old files");
        // Nothing the table knows.
        row("M_UNKNOWN: something odd. Try later", "M_UNKNOWN: something odd. Try later");
        row("", "");
    }
    void textsOfTheDaemonByRule()
    {
        QFETCH(const QString, english);
        QFETCH(const QString, expected);
        QCOMPARE(daemonText(english), spanish ? expected : english);
    }

    void countsTakeTheWordingOfTheirNumber_data()
    {
        QTest::addColumn<QString>("one");
        QTest::addColumn<QString>("many");
        QTest::addColumn<QStringList>("said"); // of one, two and none
        QTest::newRow("not changed") << "{} sticker could not be changed" << "{} stickers could not be changed"
            << (spanish ? QStringList{"No se pudo cambiar 1 sticker", "No se pudieron cambiar 2 stickers", "No se pudieron cambiar 0 stickers"}
                        : QStringList{"1 sticker could not be changed", "2 stickers could not be changed", "0 stickers could not be changed"});
        QTest::newRow("copies") << "The copy made by the sync will be removed from the networks. The stickers stay in the library."
            << "The {} copies made by the sync will be removed from the networks. The stickers stay in the library."
            << (spanish ? QStringList{"Se quitará de las redes la copia que hizo la sincronización. Los stickers siguen en la biblioteca.",
                              "Se quitarán de las redes las 2 copias que hizo la sincronización. Los stickers siguen en la biblioteca.",
                              "Se quitarán de las redes las 0 copias que hizo la sincronización. Los stickers siguen en la biblioteca."}
                        : QStringList{"The copy made by the sync will be removed from the networks. The stickers stay in the library.",
                              "The 2 copies made by the sync will be removed from the networks. The stickers stay in the library.",
                              "The 0 copies made by the sync will be removed from the networks. The stickers stay in the library."});
    }
    void countsTakeTheWordingOfTheirNumber()
    {
        QFETCH(const QString, one);
        QFETCH(const QString, many);
        QFETCH(const QStringList, said);
        QCOMPARE((QStringList{textCount(one, many, 1), textCount(one, many, 2), textCount(one, many, 0)}), said);
    }

    // The same words for any number.
    void textsThatReadRightForOneToo()
    {
        QCOMPARE(textWith("Copying… {} left", "1"), spanish ? "Copiando… pendientes: 1" : "Copying… 1 left");
        QCOMPARE(textWith("{} could not be copied", "1"), spanish ? "Sin copiar: 1" : "1 could not be copied");
        QCOMPARE(textWith("{} selected", "1"), spanish ? "Seleccionados: 1" : "1 selected");
        QCOMPARE(textWith("Removing the copies… {} left", "1"), spanish ? "Quitando las copias… quedan: 1" : "Removing the copies… 1 left");
    }

    void theQmlBridge()
    {
        const Texts bridge;
        QCOMPARE(bridge.of("Reply"), text("Reply"));
        QCOMPARE(bridge.fill("Version {}", "1.2"), spanish ? "Versión 1.2" : "Version 1.2");
        QCOMPARE(bridge.fill2("{} of {}", "1", "2"), textWith2("{} of {}", "1", "2"));
        QCOMPARE(bridge.count("{} sticker could not be changed", "{} stickers could not be changed", 1), textCount("{} sticker could not be changed", "{} stickers could not be changed", 1));
    }
};

CONFLUENCE_TEST(TextsTest, "texts")
#include "texts.moc"
