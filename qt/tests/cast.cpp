// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Cast.h"

#include "Tests.h"

#include <QQmlComponent>
#include <QQmlContext>
#include <QQmlEngine>
#include <QQuickView>

// Which stickers play.
class CastTest : public QObject
{
    Q_OBJECT
    // One of a list that is 600 high, by where its middle is.
    static Cast::Actor at(double middle, bool wants = true) { return {false, wants, middle, 600}; }
    static QList<int> playing(const QList<Cast::Actor> &actors)
    {
        const QList<bool> chosen = Cast::choose(actors);
        QList<int> out;
        for (int i = 0; i < chosen.size(); ++i)
            if (chosen[i])
                out.append(i);
        return out;
    }

private Q_SLOTS:
    void atMostThreeAndTheNewestFirst()
    {
        QCOMPARE(playing({}), QList<int>());
        QCOMPARE(playing({at(500)}), QList<int>({0}));
        // The newest are the lowest, in whatever order they came.
        QCOMPARE(playing({at(100), at(500), at(200), at(400), at(300)}), QList<int>({1, 3, 4}));
    }

    void onlyThoseWhoseMiddleIsInSight()
    {
        QCOMPARE(playing({at(-1), at(0), at(600), at(601)}), QList<int>({1, 2}));
        // Those that do not want to take no place.
        QCOMPARE(playing({at(500, false), at(400, false), at(300), at(200), at(100), at(50)}), QList<int>({2, 3, 4}));
    }

    void oneThatWasOpenedAlwaysPlays()
    {
        Cast::Actor opened = at(-5000);
        opened.opened = true;
        QCOMPARE(playing({at(100), at(200), at(300), at(400), opened}), QList<int>({2, 3, 4}));
        opened.wants = false;
        QCOMPARE(playing({at(100), at(200), opened}), QList<int>({0, 1}));
    }

    void whatIsNotScrolledIsAllInSight()
    {
        Cast::Actor alone = at(5000);
        alone.room = {};
        QCOMPARE(playing({alone}), QList<int>({0}));
    }

    // A list of eight, each 100 high, where five are seen.
    void itFollowsAList()
    {
        Cast cast;
        QQuickView window;
        window.rootContext()->setContextProperty(QStringLiteral("cast"), &cast);
        QQmlComponent component(window.engine());
        component.setData(R"(
            import QtQuick
            Flickable {
                function plays(): string { let out = ""; for (let i = 0; i < all.count; ++i) if (all.itemAt(i)?.chosen) out += i; return out; }
                property bool want: true
                property alias count: all.model
                width: 100; height: 500; contentHeight: column.height
                Column {
                    id: column
                    Repeater {
                        id: all
                        model: 8
                        Item {
                            property bool wants: parent.parent.parent.want
                            property bool chosen: false
                            property bool opened: false
                            onWantsChanged: cast.look()
                            width: 100; height: 100
                            Component.onCompleted: cast.join(this)
                        }
                    }
                }
            }
        )", QUrl());
        auto *list = qobject_cast<QQuickItem *>(component.create(window.rootContext()));
        QVERIFY2(list, qPrintable(component.errorString()));
        window.setContent(QUrl(), &component, list);
        window.show();
        const auto plays = [list] {
            QString out;
            QMetaObject::invokeMethod(list, "plays", Q_RETURN_ARG(QString, out));
            return out;
        };
        // The fifth is the last one that is seen.
        QTRY_COMPARE(plays(), "234");
        list->setProperty("contentY", 60);
        QTRY_COMPARE(plays(), "345");
        list->setProperty("contentY", 300);
        QTRY_COMPARE(plays(), "567");
        // Others are there, and further up.
        list->setProperty("count", 5);
        QTRY_COMPARE(plays(), "234");
        list->setVisible(false);
        QTRY_COMPARE(plays(), "");
        list->setVisible(true);
        QTRY_COMPARE(plays(), "234");
        list->setProperty("want", false);
        QTRY_COMPARE(plays(), "");
    }
};

CONFLUENCE_TEST(CastTest, "cast")
#include "cast.moc"
