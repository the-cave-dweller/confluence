// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "EmojiView.h"

#include "Log.h"
#include "Texts.h"

#include <QFile>
#include <QLocale>
#include <algorithm>

const QList<EmojiView::Emoji> &EmojiView::all()
{
    static const QList<Emoji> table = [] {
        QList<Emoji> out;
        QFile file(QStringLiteral(":/emoji.txt"));
        if (!file.open(QIODevice::ReadOnly)) {
            qCWarning(LOG) << "[emoji] the table is missing";
            return out;
        }
        QString group;
        const QStringList lines = QString::fromUtf8(file.readAll()).split(QLatin1Char('\n'), Qt::SkipEmptyParts);
        for (const QString &line : lines) {
            const QString first = line.section(QLatin1Char(' '), 0, 0), names = line.section(QLatin1Char(' '), 1);
            if (first == QLatin1String("#")) {
                group = names;
                continue;
            }
            Emoji one;
            one.toned = first.endsWith(QLatin1Char('+'));
            one.sign = one.toned ? first.chopped(1) : first;
            one.group = group;
            one.english = names.section(QLatin1Char('|'), 0, 0);
            one.spanish = names.section(QLatin1Char('|'), 1);
            one.words = folded(one.english + QLatin1Char(' ') + one.spanish).split(QLatin1Char(' '), Qt::SkipEmptyParts);
            out.append(one);
        }
        return out;
    }();
    return table;
}

QString EmojiView::folded(const QString &text)
{
    QString out = text.normalized(QString::NormalizationForm_D).toLower();
    out.removeIf([](QChar c) { return c.category() == QChar::Mark_NonSpacing; });
    return out;
}

EmojiView::EmojiView(QObject *parent)
    : QAbstractListModel(parent)
    , group_(QStringLiteral("smileys"))
{
    fill();
}

QVariantList EmojiView::groups() const
{
    const auto group = [](const char *id, const QString &title, const char *sign) {
        return QVariantMap{{"id", QLatin1String(id)}, {"title", title}, {"sign", QString::fromUtf8(sign)}};
    };
    return {group("smileys", text("Smileys"), "😀"), group("people", text("People"), "👋"), group("nature", text("Animals and nature"), "🐶"),
        group("food", text("Food and drink"), "🍔"), group("travel", text("Travel and places"), "🚗"), group("activities", text("Activities"), "⚽"),
        group("objects", text("Objects"), "💡"), group("symbols", text("Symbols"), "❤️"), group("flags", text("Flags"), "🏁")};
}

void EmojiView::setGroup(const QString &group)
{
    if (group == group_)
        return;
    group_ = group;
    fill();
}

void EmojiView::setQuery(const QString &query)
{
    if (query == query_)
        return;
    query_ = query;
    fill();
}

void EmojiView::fill()
{
    beginResetModel();
    shown_.clear();
    const QStringList wanted = folded(query_).split(QLatin1Char(' '), Qt::SkipEmptyParts);
    const QList<Emoji> &table = all();
    for (int i = 0; i < table.size(); ++i) {
        const Emoji &one = table[i];
        // Every word begins one of its own.
        const bool found = std::all_of(wanted.begin(), wanted.end(), [&one](const QString &word) {
            return std::any_of(one.words.begin(), one.words.end(), [&word](const QString &own) { return own.startsWith(word); });
        });
        if (wanted.isEmpty() ? one.group == group_ : found)
            shown_.append(i);
    }
    endResetModel();
    Q_EMIT changed();
}

QStringList EmojiView::tones(const QString &emoji) const
{
    const QList<Emoji> &table = all();
    const auto one = std::find_if(table.begin(), table.end(), [&emoji](const Emoji &one) { return one.sign == emoji; });
    if (one == table.end() || !one->toned)
        return {};
    // The colour goes after the first sign, in the place of the mark that asks
    // for a coloured picture.
    const char32_t base = emoji.toUcs4().first();
    const qsizetype size = QChar::requiresSurrogates(base) ? 2 : 1;
    QString rest = emoji.mid(size);
    if (rest.startsWith(QChar(0xFE0F)))
        rest.remove(0, 1);
    QStringList out{emoji};
    for (char32_t tone = 0x1F3FB; tone <= 0x1F3FF; ++tone)
        out.append(emoji.left(size) + QString::fromUcs4(&tone, 1) + rest);
    return out;
}

QVariant EmojiView::data(const QModelIndex &index, int role) const
{
    if (!checkIndex(index, CheckIndexOption::IndexIsValid))
        return {};
    const Emoji &one = all()[shown_[index.row()]];
    switch (role) {
    case EmojiRole:
        return one.sign;
    case NameRole:
        return QLocale().language() == QLocale::Spanish ? one.spanish : one.english;
    }
    return {};
}

QHash<int, QByteArray> EmojiView::roleNames() const
{
    return {{EmojiRole, "emoji"}, {NameRole, "name"}};
}
