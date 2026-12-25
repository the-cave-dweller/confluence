// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Links.h"
#include "Tests.h"

#include <QQmlComponent>
#include <QQmlEngine>
#include <QQuickItem>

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
    void aLinkThatIsTappedTwiceOpensOnce()
    {
        links::Last last;
        QVERIFY(last.opens("https://a.example", 10'000));
        QVERIFY(!last.opens("https://a.example", 10'200) && !last.opens("https://a.example", 10'400));
        // Another one opens, and the same one when the user wants it again.
        QVERIFY(last.opens("https://b.example", 10'400));
        QVERIFY(!last.opens("https://b.example", 10'700));
        QVERIFY(last.opens("https://b.example", 11'100));
    }

    void onlyALinkBecomesMarkup()
    {
        QCOMPARE(links::markup("No <b>link</b> & nothing"), "");
        QCOMPARE(links::markup(""), "");
        QCOMPARE(links::markup("https://a.example"), "<a href=\"https://a.example\">https://a.example</a>");
        // What somebody wrote stays as it was written.
        QCOMPARE(links::markup("<b>Look</b>: https://a.example/?a=1&b='2' & <a href=\"http://b.example\">here</a>"),
            "&lt;b&gt;Look&lt;/b&gt;: "
            "<a href=\"https://a.example/?a=1&b='2\">https://a.example/?a=1&amp;b='2</a>' &amp; "
            "&lt;a href=&quot;<a href=\"http://b.example\">http://b.example</a>&quot;&gt;here&lt;/a&gt;");
        // Also its lines and its spaces.
        QCOMPARE(links::markup("a  b\r\n c\n\nhttps://a.example d "),
            "a&nbsp; b<br>&nbsp;c<br><br><a href=\"https://a.example\">https://a.example</a> d&nbsp;");
        // Spaces that hold two words together still do, and the wide ones stay
        // about as wide: this kind of markup takes all of them for a common one.
        const auto before = [](const QString &text) { return links::markup(text + QStringLiteral(" https://a.example")).section(QStringLiteral(" <a "), 0, 0); };
        QCOMPARE(before("10\u202f000\u00a0m, 1\u2007200"), "10&nbsp;000&nbsp;m, 1&nbsp;200");
        QCOMPARE(before("a\u3000b\u2003c\u2002d\u2009e"), "a&nbsp;&nbsp;&nbsp; b&nbsp;&nbsp;&nbsp; c&nbsp; d e");
        QCOMPARE(before("\u3000a \u3000 b"), "&nbsp;&nbsp;&nbsp; a&nbsp;&nbsp;&nbsp;&nbsp;&nbsp; b");
        // Nothing that is no page can be reached.
        for (const char *text : {"javascript:alert(1)", "file:///etc/passwd", "tel:112"})
            QCOMPARE(links::markup(text), "");
    }

    // The same letters take the same place, and the link is what was written.
    void whatIsShownIsWhatWasWritten()
    {
        QQmlEngine engine;
        const auto shows = [&engine](const QString &text, bool marked) {
            QQmlComponent component(&engine);
            component.setData("import QtQuick\nText { property string find: \"\"; font.underline: true; font.pixelSize: 16 }", {});
            std::unique_ptr<QQuickItem> item(qobject_cast<QQuickItem *>(component.create()));
            item->setProperty("textFormat", marked ? 4 : 0);
            item->setProperty("text", text);
            return item;
        };
        const auto linkIn = [](QQuickItem *item) {
            for (qreal y = 4; y < item->implicitHeight(); y += 4)
                for (qreal x = 2; x < item->implicitWidth(); x += 4) {
                    QString link;
                    QMetaObject::invokeMethod(item, "linkAt", Q_RETURN_ARG(QString, link), Q_ARG(qreal, x), Q_ARG(qreal, y));
                    if (!link.isEmpty())
                        return link;
                }
            return QString();
        };
        for (const char *text : {"https://a.example", "https://a.example/%20%1%2", "10\u00a0000 https://a.example", "    four https://a.example\n    more", "Look: https://a.example/?a=1&b=2 and tell me", "https://a.example/?q=&amp;b=1", "<b>Bold</b> & <i> https://a.example </i> &lt;",
                 "one  two   three https://a.example", " https://a.example ", "One\n\n  Two\nhttps://a.example\nThree", "<img src=\"file:///x.png\"> https://a.example \"yes\" 'no'",
                 "https://münchen.example/straße 🔭 &euro; &#65; https"}) {
            const QString written = QString::fromUtf8(text);
            const auto plain = shows(written, false), marked = shows(links::markup(written), true);
            QVERIFY2(std::abs(plain->implicitWidth() - marked->implicitWidth()) < 1, qPrintable(QStringLiteral("%1: %2 and %3").arg(written).arg(plain->implicitWidth()).arg(marked->implicitWidth())));
            QCOMPARE(marked->implicitHeight(), plain->implicitHeight());
            QCOMPARE(linkIn(marked.get()), links::of(written).first());
        }
    }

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
