// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Previews.h"

#include "Tests.h"

// What the links in a conversation look like, and which are asked for. The
// cases are those of the GTK interface, by the same names.
class PreviewsTest : public QObject
{
    Q_OBJECT
    static QJsonObject message(const QJsonObject &content) { return {{"content", content}}; }
    static QJsonObject text(const QString &body) { return message({{"type", "text"}, {"body", body}}); }
    static Card card(const QString &title) { return {{}, title, {}, {}, {}}; }

private Q_SLOTS:
    void theFirstLinkOfATextIsTheOneThatIsShown()
    {
        QCOMPARE(Previews::linkOf(text("Look: https://a.example/x, and http://b.example.")), "https://a.example/x");
        QCOMPARE(Previews::linkOf(text("(http://b.example) https://a.example")), "http://b.example");
        for (const char *body : {"", "No link", "example.org", "ftp://a.example", "mailto:ana@a.example", "javascript:alert(1)"})
            QCOMPARE(Previews::linkOf(text(body)), "");
        // Only what somebody wrote as a message, and not what stands with a
        // picture or tells of something.
        for (const QJsonObject &content : {QJsonObject{{"type", "media"}, {"kind", "image"}, {"caption", "https://a.example"}},
                 QJsonObject{{"type", "notice"}, {"body", "https://a.example"}}, QJsonObject{{"type", "deleted"}}})
            QCOMPARE(Previews::linkOf(message(content)), "");
    }

    void aLinkIsAskedForOnce()
    {
        Previews previews;
        previews.want(true);
        const QList<QJsonObject> seen{text("https://a.example"), text("https://a.example and https://c.example"), text("Hello"), text("See https://b.example!")};
        QCOMPARE(previews.ask(seen), QStringList({"https://a.example", "https://b.example"}));
        // Neither while the answer is on its way, nor after it, nor when there
        // was nothing to tell.
        QCOMPARE(previews.ask(seen), QStringList());
        QVERIFY(previews.came("https://a.example", card("A")));
        QVERIFY(!previews.came("https://b.example", card(" ")));
        QCOMPARE(previews.ask(seen), QStringList());
        QCOMPARE(*previews.cardOf(seen[1]), card("A"));
        QVERIFY(!previews.cardOf(seen[2]) && !previews.cardOf(seen[3]));
    }

    void nothingIsAskedNorShownWhileTheUserDoesNotWantIt()
    {
        Previews previews;
        const QJsonObject one = text("https://a.example");
        QCOMPARE(previews.ask({one}), QStringList());
        QVERIFY(previews.want(true) && !previews.want(true));
        QCOMPARE(previews.ask({one}), QStringList("https://a.example"));
        QVERIFY(previews.came("https://a.example", card("A")));
        QVERIFY(previews.want(false));
        QVERIFY(!previews.cardOf(one) && previews.known(one));
        QCOMPARE(previews.ask({text("https://b.example")}), QStringList());
        // What is known already comes back without asking.
        QVERIFY(previews.want(true) && previews.cardOf(one));
        QCOMPARE(previews.ask({one}), QStringList());
    }

    void aCardThatSaysNothingIsNone()
    {
        Card site{"A", {}, {}, {}, {}};
        QVERIFY(!Previews::saysSomething(site));
        site.picture = "/there.jpg";
        QVERIFY(Previews::saysSomething(site));
        QVERIFY(Previews::saysSomething({"A", {}, "All of it", {}, {}}));
        QVERIFY(!Previews::saysSomething({"A", " ", {}, {}, {}}));
    }
};

CONFLUENCE_TEST(PreviewsTest, "previews")
#include "previews.moc"
