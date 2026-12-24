// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Texts.h"

#include <QFile>
#include <QHash>
#include <QJsonDocument>
#include <QJsonObject>
#include <QRegularExpression>

namespace {

bool spanish()
{
    static const bool yes = [] {
        for (const char *name : {"LC_ALL", "LC_MESSAGES", "LANG"}) {
            const QByteArray value = qgetenv(name);
            if (!value.isEmpty())
                return value.startsWith("es");
        }
        return false;
    }();
    return yes;
}

const QHash<QString, QString> &table()
{
    static const QHash<QString, QString> all = [] {
        QHash<QString, QString> out;
        QFile file(QStringLiteral(":/texts.json"));
        if (file.open(QIODevice::ReadOnly)) {
            const QJsonObject object = QJsonDocument::fromJson(file.readAll()).object();
            for (auto it = object.begin(); it != object.end(); ++it)
                out.insert(it.key(), it.value().toString());
        }
        return out;
    }();
    return all;
}

} // namespace

QString text(const QString &english)
{
    return spanish() ? table().value(english, english) : english;
}

QString textWith(const QString &english, const QString &argument)
{
    QString out = text(english);
    const qsizetype at = out.indexOf(QLatin1String("{}"));
    return at < 0 ? out : out.replace(at, 2, argument);
}

QString daemonText(const QString &english)
{
    if (!spanish() || table().contains(english))
        return text(english);
    // A prompt may carry a hint of the user's own after it.
    const QString mark = QStringLiteral(" (hint: ");
    if (const qsizetype at = english.indexOf(mark); at >= 0)
        return daemonText(english.left(at)) + QStringLiteral(" (pista: ") + english.mid(at + mark.size());
    // Several known sentences in a row.
    static const QRegularExpression gap(QStringLiteral("(?<=\\.) "));
    QStringList parts = english.split(gap);
    for (QString &part : parts)
        part = text(part);
    return parts.join(QLatin1Char(' '));
}
