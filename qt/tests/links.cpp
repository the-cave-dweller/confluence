// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Links.h"
#include "Tests.h"

// Where the links of a text are. The cases are those of the GTK interface, by
// the same names.
class LinksTest : public QObject
{
    Q_OBJECT
    static QStringList links(const char *text)
    {
        const QString all = QString::fromUtf8(text);
        QStringList out;
        const QList<links::Range> found = links::find(all);
        for (const links::Range &one : found)
            out.append(all.sliced(one.at, one.length));
        return out;
    }

private Q_SLOTS:
    void aLinkGoesUpToTheEndOfItsAddress()
    {
        QCOMPARE(links("https://example.org"), QStringList("https://example.org"));
        QCOMPARE(links("See http://example.org/a?b=c&d=%20#e and tell me"), QStringList("http://example.org/a?b=c&d=%20#e"));
        QCOMPARE(links("one\nhttps://a.example\nhttps://b.example/\t"), QStringList({"https://a.example", "https://b.example/"}));
        QCOMPARE(links("HTTPS://Example.org/A"), QStringList("HTTPS://Example.org/A"));
        QCOMPARE(links("http://localhost:8080/x http://[::1]/ https://münchen.example/straße"),
            QStringList({"http://localhost:8080/x", "http://[::1]/", "https://münchen.example/straße"}));
        // One in an address is a part of it.
        QCOMPARE(links("https://a.example/?to=https://b.example/"), QStringList("https://a.example/?to=https://b.example/"));
    }

    void whatTheSentencePutsAfterItIsLeftOut()
    {
        for (const char *after : {".", ",", ";", ":", "!", "?", "...", "…", ")", "]", "}", ").", "?)", "'", "\"", ">", "»", "”", "’", "。", "）"}) {
            const QByteArray text = QByteArray("https://example.org/a") + after;
            QCOMPARE(links(text), QStringList("https://example.org/a"));
            QCOMPARE(links(text + " And more"), QStringList("https://example.org/a"));
        }
        QCOMPARE(links("(see https://example.org/a)"), QStringList("https://example.org/a"));
        QCOMPARE(links("<https://example.org/a>, \"http://b.example\"."), QStringList({"https://example.org/a", "http://b.example"}));
        // A bracket of its own stays.
        QCOMPARE(links("https://example.org/Comet_(1997)"), QStringList("https://example.org/Comet_(1997)"));
        QCOMPARE(links("(https://example.org/Comet_(1997))."), QStringList("https://example.org/Comet_(1997)"));
        QCOMPARE(links("https://example.org/a.b,c;d!e"), QStringList("https://example.org/a.b,c;d!e"));
    }

    void aTextAboutLinksHasNone()
    {
        for (const char *text : {"", "http", "The https of the site", "http://", "https://.", "https:// example.org", "http:/example.org", "http:example.org",
                 "ftp://example.org", "www.example.org", "javascript:alert(1)", "xhttp://example.org", "http://)", "https://..."})
            QCOMPARE(links(text), QStringList());
    }

    void noLetterIsCutInTwo()
    {
        QCOMPARE(links("¡Mira!https://example.org/ñ…"), QStringList("https://example.org/ñ"));
        QCOMPARE(links("🔭https://example.org/🔭 🔭"), QStringList("https://example.org/🔭"));
        QCOMPARE(links("é http"), QStringList());
        // One whose address begins with a letter of two halves.
        QCOMPARE(links("https://𐐀.example"), QStringList("https://𐐀.example"));
        // A mark that turns the direction of the text ends it.
        QCOMPARE(links("https://example.org/\u202egpj.exe"), QStringList("https://example.org/"));
    }

    void eachLinkIsThereOnce()
    {
        QCOMPARE(links::of("https://a.example, https://b.example and https://a.example"), QStringList({"https://a.example", "https://b.example"}));
        QCOMPARE(links::of("none"), QStringList());
    }
};

CONFLUENCE_TEST(LinksTest, "links")
#include "links.moc"
