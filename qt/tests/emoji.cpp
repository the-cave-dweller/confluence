// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "EmojiView.h"

#include "Tests.h"

#include <QSet>

// The emoji to choose from.
class EmojiTest : public QObject
{
    Q_OBJECT
    static QStringList shown(const EmojiView &view)
    {
        QStringList out;
        for (int row = 0; row < view.rowCount(); ++row)
            out.append(view.index(row).data(EmojiView::EmojiRole).toString());
        return out;
    }

private Q_SLOTS:
    void eachOneIsThereOnceWithItsWords()
    {
        QSet<QString> signs, groups;
        EmojiView view;
        for (const QVariant &group : view.groups())
            groups.insert(group.toMap()["id"].toString());
        for (const EmojiView::Emoji &one : EmojiView::all()) {
            QVERIFY2(!one.sign.isEmpty() && !signs.contains(one.sign), qPrintable(one.sign));
            QVERIFY2(!one.english.isEmpty() && !one.spanish.isEmpty(), qPrintable(one.sign));
            QVERIFY2(groups.contains(one.group), qPrintable(one.group));
            signs.insert(one.sign);
        }
        QVERIFY(signs.size() > 900);
        for (const QString &group : std::as_const(groups)) {
            view.setGroup(group);
            QVERIFY(view.rowCount() > 40);
        }
    }

    void wordsAreFoundInBothLanguagesFromTheirBeginning()
    {
        EmojiView view;
        const auto found = [&view](const QString &query) {
            view.setQuery(query);
            return shown(view);
        };
        QVERIFY(found("coraz").contains("❤️"));
        QVERIFY(found("heart").contains("❤️"));
        QCOMPARE(found("corazon rojo"), QStringList{"❤️"});
        QCOMPARE(found("CORAZÓN rojo"), QStringList{"❤️"});
        QCOMPARE(found("razon"), QStringList());
        QCOMPARE(found("mexico"), QStringList{"🇲🇽"});
        // Without a word it is the group again.
        view.setGroup("flags");
        QVERIFY(found("  ").contains("🇲🇽") && !shown(view).contains("❤️"));
    }

    void somebodyComesInEveryColour()
    {
        const EmojiView view;
        QCOMPARE(view.tones("👍"), QStringList({"👍", "👍🏻", "👍🏼", "👍🏽", "👍🏾", "👍🏿"}));
        QCOMPARE(view.tones("✌️"), QStringList({"✌️", "✌🏻", "✌🏼", "✌🏽", "✌🏾", "✌🏿"}));
        QVERIFY(view.tones("🍕").isEmpty());
        QVERIFY(view.tones("none").isEmpty());
    }
};

CONFLUENCE_TEST(EmojiTest, "emoji")
#include "emoji.moc"
