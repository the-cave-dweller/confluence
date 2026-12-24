// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Targets.h"

#include "Accounts.h"
#include "Link.h"
#include "Tests.h"

// Where a message can be forwarded to.
class TargetsTest : public QObject
{
    Q_OBJECT
    static QJsonObject chat(const char *account, const char *name, int last, const char *kept = "")
    {
        return {{"account", account}, {"id", name}, {"name", name}, {"last_ts", last}, {"pinned", !qstrcmp(kept, "pinned")}, {"archived", !qstrcmp(kept, "archived")}};
    }
    static QStringList names(const QString &query)
    {
        const QList<QJsonObject> all{chat("a", "Ana", 10), chat("b", "Luis", 30), chat("a", "Old flat", 90, "archived"), chat("b", "Mariana", 20), chat("a", "Family", 5, "pinned")};
        QStringList out;
        for (const QJsonObject &chat : Targets::choose(all, query))
            out.append(chat["name"].toString());
        return out;
    }

private Q_SLOTS:
    void everyChatOfEveryAccountIsThereInTheOrderOfTheList()
    {
        QCOMPARE(names(""), QStringList({"Family", "Luis", "Mariana", "Ana", "Old flat"}));
    }

    void aChatIsFoundByAnyPartOfItsName()
    {
        QCOMPARE(names(" ana "), QStringList({"Mariana", "Ana"}));
        QCOMPARE(names("FLAT"), QStringList({"Old flat"}));
        QCOMPARE(names("nobody"), QStringList());
    }

    // Two that differ only in it are told apart by it.
    void aChatHasTheMarkOfItsNetwork()
    {
        Link link;
        Accounts accounts(&link);
        ChatList chats(&link, &accounts);
        accounts.replace({QJsonObject{{"id", "a"}, {"protocol", "matrix"}}, QJsonObject{{"id", "b"}, {"protocol", "telegram"}}});
        QJsonObject bridged = chat("a", "Ana", 30);
        bridged["network"] = "whatsapp";
        chats.replace({bridged, chat("a", "Luis", 20), chat("b", "Family", 10)});
        Targets targets(&chats, &accounts);
        targets.open();
        QStringList marks;
        for (int row = 0; row < targets.rowCount(); ++row)
            marks.append(targets.index(row).data(Targets::NetworkIconRole).toString());
        QCOMPARE(marks, QStringList({"confluence-whatsapp-symbolic", "confluence-matrix-symbolic", "confluence-telegram-symbolic"}));
    }
};

CONFLUENCE_TEST(TargetsTest, "targets")
#include "targets.moc"
