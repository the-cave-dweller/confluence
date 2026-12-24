// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "OneFile.h"

#include "Log.h"
#include "Messages.h"
#include "Paths.h"

#include <QDateTime>
#include <QFileInfo>
#include <QSaveFile>
#include <algorithm>

bool onefile::liesIn(const QString &folder, const QString &file)
{
    const QString above = QFileInfo(folder).canonicalFilePath(), path = QFileInfo(file).canonicalFilePath();
    return !above.isEmpty() && path.startsWith(above + QLatin1Char('/'));
}

bool onefile::isOurs(const QString &path)
{
    return liesIn(paths::cacheDir() + QStringLiteral("/media"), path);
}

bool onefile::mayLeave(const QJsonObject &message)
{
    return messages::isMedia(message) && !message["protected"].toBool() && !message["content"]["view_once"].toBool();
}

QString onefile::copyName(const QJsonObject &message)
{
    const QJsonObject content = message["content"].toObject();
    // A name comes from the network and is not to lead into other folders.
    QString own = content["file_name"].toString();
    own.replace(QLatin1Char('/'), QLatin1Char('_')).replace(QChar(0), QLatin1Char('_'));
    if (std::any_of(own.cbegin(), own.cend(), [](QChar c) { return c != QLatin1Char('.') && c != QLatin1Char(' '); }))
        return own;
    const QString when = QDateTime::fromMSecsSinceEpoch(message["ts"].toInteger()).toString(QStringLiteral("yyyy-MM-dd HH.mm.ss"));
    const QString extension = QFileInfo(content["path"].toString()).suffix();
    return messages::kindName(content["kind"].toString()) + QLatin1Char(' ') + when + (extension.isEmpty() ? QString() : QLatin1Char('.') + extension);
}

bool onefile::copy(const QString &from, const QString &to)
{
    QFile source(from);
    // Over itself there is nothing to do, and it would be emptied first.
    if (const QString there = QFileInfo(to).canonicalFilePath(); !there.isEmpty() && there == QFileInfo(from).canonicalFilePath())
        return true;
    QSaveFile target(to);
    // In a folder where only the file itself may be written.
    target.setDirectWriteFallback(true);
    if (!source.open(QIODevice::ReadOnly) || !target.open(QIODevice::WriteOnly)) {
        qCWarning(LOG) << "[file] a copy cannot be made:" << source.error() << target.error();
        return false;
    }
    QByteArray part(1 << 18, Qt::Uninitialized);
    qint64 read;
    while ((read = source.read(part.data(), part.size())) > 0)
        if (target.write(part.constData(), read) != read)
            break;
    if (read != 0) {
        qCWarning(LOG) << "[file] a copy ended early:" << source.error() << target.error();
        target.cancelWriting();
        return false;
    }
    return target.commit();
}
