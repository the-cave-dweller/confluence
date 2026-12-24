// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QMap>
#include <QTest>
#include <functional>

// The tests of the program, by name. A test is a file of this folder with a
// class of Qt Test in it: `paging.cpp` ends in
//
//     CONFLUENCE_TEST(PagingTest, "paging")
//     #include "paging.moc"
//
// and ctest runs it as `paging` after the next build. main.cpp gives it a
// folder of its own as home; none may need a window, a bus or a daemon.
inline QMap<QString, std::function<int(const QStringList &)>> &tests()
{
    static QMap<QString, std::function<int(const QStringList &)>> all;
    return all;
}

#define CONFLUENCE_TEST(Class, name) \
    static const auto registered = tests().insert(QStringLiteral(name), [](const QStringList &arguments) { \
        Class test; \
        return QTest::qExec(&test, arguments); \
    });
