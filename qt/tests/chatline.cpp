// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "ChatLine.h"

#include "Tests.h"
#include "Texts.h"

// The line under a chat in the list. The cases are those of the GTK interface,
// by the same names.
class ChatLineTest : public QObject
{
    Q_OBJECT
    static QJsonObject said(const char *preview) { return {{"kind", "direct"}, {"preview", preview}}; }
    static QJsonObject inGroup(const char *preview) { return {{"kind", "group"}, {"preview", preview}}; }

private Q_SLOTS:
    void theSignOfTheServiceBecomesAnIconAndAWord()
    {
        const struct {
            const char *sign, *icon, *word;
        } all[] = {
            {"📷", "pictures", "Photo"},
            {"🎬", "film", "Video"},
            {"🎵", "music", "Audio"},
            {"🎤", "mic", "Voice message"},
            {"🏷", "confluence-sticker-symbolic", "Sticker"},
            {"📎", "attach", "File"},
            {"📹", "camera", "Video call"},
            {"📞", "phone", "Voice call"},
        };
        for (const auto &one : all) {
            const Preview preview = Preview::of(said(one.sign));
            QCOMPARE(preview.icon, one.icon);
            QCOMPARE(preview.text, text(one.word));
            QVERIFY(!preview.deleted && preview.sender.isEmpty());
        }
        // What is said with it takes the place of the word.
        QCOMPARE(Preview::of(said("📷 Sunset from the roof")), (Preview{{}, "pictures", "Sunset from the roof"}));
        QCOMPARE(Preview::of(said("📎 Notes.txt")), (Preview{{}, "attach", "Notes.txt"}));
        QCOMPARE(Preview::of(said("🚫")), (Preview{{}, {}, text("Message deleted"), true}));
    }

    void aTextStaysAsItWasWritten()
    {
        for (const char *written : {"See you at 8", "📷!", "🏷\ufe0f on sale", "📞 me at 8", "🚫 no", "🎲 5", "", "Poll: Pizza?"})
            QCOMPARE(Preview::of(said(written)), (Preview{{}, {}, written}));
    }

    void inAGroupTheSenderGoesFirst()
    {
        const Preview sticker = Preview::of(inGroup("Carlos: 🏷"));
        QCOMPARE(sticker, (Preview{"Carlos", "confluence-sticker-symbolic", text("Sticker")}));
        QCOMPARE(sticker.line(), "Carlos: " + text("Sticker"));
        // Only the first one is the sender.
        QCOMPARE(Preview::of(inGroup("Ana: look: here")), (Preview{"Ana", {}, "look: here"}));
        QVERIFY(Preview::of(inGroup("Ana: 🚫")).deleted);
        // What the user wrote comes without a name, as what happened does.
        QJsonObject own = inGroup("Poll: Pizza?");
        own["last_outgoing"] = true;
        QCOMPARE(Preview::of(own).sender, "");
        QCOMPARE(Preview::of(inGroup("Ana left")).sender, "");
        QCOMPARE(Preview::of(inGroup(": nobody")).text, ": nobody");
        // With one person there is nobody to tell apart.
        QCOMPARE(Preview::of(said("Note: buy bread")).sender, "");
    }

    void onlyTheLastOwnMessageSaysHowFarItGot()
    {
        const auto of = [](const QJsonObject &chat) { return chatline::delivery(chat, Preview::of(chat)); };
        const auto own = [](const char *status, const char *preview) {
            QJsonObject chat = said(preview);
            chat["last_outgoing"] = true;
            chat["last_status"] = status;
            return chat;
        };
        for (const char *status : {"pending", "sent", "delivered", "read", "failed"})
            QCOMPARE(of(own(status, "Hello")), status);
        QCOMPARE(of(said("Hello")), "");
        // A call was not sent, and an empty chat has nothing that was.
        QCOMPARE(of(own("sent", "📞")), "");
        QCOMPARE(of(own("sent", "")), "");
    }

    void rowsHaveTheirSizes()
    {
        QCOMPARE(chatline::measure(true, false), (chatline::Measure{52, 72}));
        QCOMPARE(chatline::measure(false, false), (chatline::Measure{44, 64}));
        for (const bool narrow : {true, false})
            QCOMPARE(chatline::measure(narrow, true), (chatline::Measure{36, 56}));
        QCOMPARE(chatline::countText(3), "3");
        QCOMPARE(chatline::countText(99), "99");
        QCOMPARE(chatline::countText(100), "99+");
    }
};

CONFLUENCE_TEST(ChatLineTest, "chatline")
#include "chatline.moc"
