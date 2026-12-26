// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Texts.h"

#include <QFile>
#include <QHash>
#include <QJsonDocument>
#include <QJsonObject>
#include <algorithm>
#include <utility>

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

const QString hole = QStringLiteral("{}");

QString filled(QString pattern, const QString &argument)
{
    const qsizetype at = pattern.indexOf(hole);
    return at < 0 ? pattern : pattern.replace(at, hole.size(), argument);
}

// The entries with a place to fill in, the most telling one first: of two
// that fit the same text, the one that says more of it.
const QStringList &patterns()
{
    static const QStringList all = [] {
        QStringList out;
        for (auto it = table().keyBegin(); it != table().keyEnd(); ++it) {
            if (it->contains(hole))
                out.append(*it);
        }
        std::sort(out.begin(), out.end(), [](const QString &a, const QString &b) { return a.size() != b.size() ? a.size() > b.size() : a < b; });
        return out;
    }();
    return all;
}

// What stands for the `{}` of a pattern in a text, when the rest of the two is
// the same and that part is on one line; empty otherwise.
QString fit(const QString &pattern, const QString &english)
{
    const qsizetype at = pattern.indexOf(hole);
    const QStringView before = QStringView(pattern).left(at), after = QStringView(pattern).mid(at + hole.size());
    if (english.size() <= before.size() + after.size() || !english.startsWith(before) || !english.endsWith(after))
        return {};
    const QString inner = english.mid(before.size(), english.size() - before.size() - after.size());
    return inner.contains(QLatin1Char('\n')) ? QString() : inner;
}

bool isNumber(const QString &text)
{
    return !text.isEmpty() && std::all_of(text.begin(), text.end(), [](QChar c) { return c >= u'0' && c <= u'9'; });
}

// Whether an entry is no more than a number and what it counts, as in
// "{} files". Such an entry fits nothing but a number: any sentence that ends
// in that word would do otherwise.
bool counts(const QString &pattern)
{
    return pattern.startsWith(QLatin1String("{} ")) && pattern.indexOf(QLatin1Char(' '), 3) < 0;
}

// The Spanish for a length of time as the daemon and the networks write it,
// as in "5 minutes".
QString span(const QString &english)
{
    static const QStringList spans{QStringLiteral("1 second"), QStringLiteral("{} seconds"), QStringLiteral("1 minute"), QStringLiteral("{} minutes"),
        QStringLiteral("1 hour"), QStringLiteral("{} hours")};
    for (const QString &one : spans) {
        if (one == english)
            return table().value(one);
        if (const QString number = one.contains(hole) ? fit(one, english) : QString(); isNumber(number))
            return filled(table().value(one), number);
    }
    return {};
}

// The Spanish for a text the table holds: as it is, or with a name or a
// number where the entry has its `{}`, as in "Poll: Lunch?".
std::optional<QString> direct(const QString &english)
{
    if (const auto whole = table().constFind(english); whole != table().constEnd())
        return *whole;
    // A sentence that asks to wait: the time in it is translated too. Only
    // there: a poll may well be called "5 minutes".
    for (const QString &pattern : patterns())
        if (pattern.contains(QLatin1String("wait {}")))
            if (const QString time = span(fit(pattern, english)); !time.isEmpty())
                return filled(table().value(pattern), time);
    for (const QString &pattern : patterns())
        if (const QString inner = fit(pattern, english); !inner.isEmpty() && (!counts(pattern) || isNumber(inner)))
            return filled(table().value(pattern), inner);
    return std::nullopt;
}

QString spanishOf(const QString &english)
{
    if (const std::optional<QString> known = direct(english))
        return *known;
    // What a message is, and under it the text that came with it.
    if (const qsizetype at = english.indexOf(QLatin1Char('\n')); at >= 0)
        return spanishOf(english.left(at)) + english.mid(at);
    // A prompt may carry a hint of the user's own after it.
    const QLatin1String hint(" (hint: ");
    if (const qsizetype at = english.indexOf(hint); at >= 0) {
        const QString head = english.left(at), said = spanishOf(head);
        return said == head ? english : said + QStringLiteral(" (pista: ") + english.mid(at + hint.size());
    }
    // An error and its cause, as in "could not sign in: the server does not
    // answer". The longest known beginning is the error.
    const QLatin1String colon(": ");
    for (qsizetype at = english.lastIndexOf(colon); at >= 0; at = at > 0 ? english.lastIndexOf(colon, at - 1) : -1) {
        if (const std::optional<QString> error = direct(english.left(at)))
            return *error + colon + spanishOf(english.mid(at + colon.size()));
    }
    // Several sentences in a row, as in "That code is not right. Enter the
    // code…".
    const QStringList parts = english.split(QStringLiteral(". "));
    if (parts.size() < 2)
        return english;
    QStringList said;
    bool changed = false;
    for (qsizetype i = 0; i < parts.size(); ++i) {
        const QString part = i + 1 < parts.size() ? parts[i] + QLatin1Char('.') : parts[i];
        said.append(spanishOf(part));
        changed = changed || said.last() != part;
    }
    return changed ? said.join(QLatin1Char(' ')) : english;
}

// What is known of an error, in English and in Spanish.
std::optional<std::pair<QString, QString>> knownOf(const QString &error)
{
    if (const std::optional<QString> whole = direct(error))
        return std::pair(error, *whole);
    const QLatin1String colon(": ");
    for (qsizetype at = error.lastIndexOf(colon); at >= 0; at = at > 0 ? error.lastIndexOf(colon, at - 1) : -1) {
        const QString beginning = error.left(at);
        const std::optional<QString> said = direct(beginning);
        if (!said)
            continue;
        const auto cause = knownOf(error.mid(at + colon.size()));
        return cause ? std::pair(beginning + colon + cause->first, *said + colon + cause->second) : std::pair(beginning, *said);
    }
    const qsizetype first = error.indexOf(colon);
    return first < 0 ? std::nullopt : knownOf(error.mid(first + colon.size()));
}

} // namespace

QString text(const QString &english)
{
    return spanish() ? table().value(english, english) : english;
}

QString textWith(const QString &english, const QString &argument)
{
    return filled(text(english), argument);
}

QString textWith2(const QString &english, const QString &first, const QString &second)
{
    const QString pattern = text(english);
    const qsizetype at = pattern.indexOf(hole);
    if (at < 0)
        return pattern;
    return pattern.left(at) + first + filled(pattern.mid(at + hole.size()), second);
}

QChar decimalMark()
{
    return spanish() ? QLatin1Char(',') : QLatin1Char('.');
}

QString textCount(const QString &one, const QString &many, qsizetype count)
{
    return textWith(count == 1 ? one : many, QString::number(count));
}

QString daemonText(const QString &english)
{
    return spanish() ? spanishOf(english) : english;
}

std::optional<QString> knownText(const QString &error)
{
    const auto known = knownOf(error);
    return known ? std::optional(spanish() ? known->second : known->first) : std::nullopt;
}
