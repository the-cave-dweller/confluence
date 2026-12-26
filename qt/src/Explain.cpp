// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Explain.h"

#include "Log.h"
#include "Networks.h"
#include "Texts.h"

#include <QRegularExpression>
#include <algorithm>
#include <optional>

namespace {

// Parts of the errors that come from having no connection, in lower case. What
// stands around them says nothing to the user. Each is long enough to leave out
// what says more: a proxy that does not answer, a call or a bridge that is not
// connected.
constexpr const char *NO_CONNECTION[] = {
    "no connection",
    "connection lost",
    "the account is not connected",
    "whatsapp is not connected",
    "is offline",
    "the server does not answer",
    "telegram does not answer",
    "the network did not answer in time",
    "deadline has elapsed",
    "timed out",
    "error sending request",
    "network is unreachable",
    "no route to host",
    "connection refused",
    "connection reset",
    "dns error",
};

// The same for the daemon, which its link is not connected to.
constexpr const char *NO_SERVICE[] = {"not connected to the background service", "the background service went away", "background service: "};

struct Reason {
    enum { NoService, NoConnection, Said, Unknown } kind;
    // In the words of the daemon or of the network, in the user's language.
    QString words = {};
};

template <typename Parts>
bool hasAny(const QString &text, const Parts &parts)
{
    return std::any_of(std::begin(parts), std::end(parts), [&text](const char *part) { return text.contains(QLatin1String(part)); });
}

// Whether the daemon says that an account is not connected, by its id.
bool isOfAnAccount(const QString &small)
{
    static const QRegularExpression of(QStringLiteral("^account [^ ]+ is not connected$"));
    return of.match(small).hasMatch();
}

// Whether a part of an error comes from having no connection.
bool isUnreached(const QString &part)
{
    const QString small = part.toLower();
    return hasAny(small, NO_CONNECTION) || isOfAnAccount(small);
}

const QString COLON = QStringLiteral(": ");

Reason reasonOf(const QString &error)
{
    if (hasAny(error, NO_SERVICE))
        return {Reason::NoService};
    // This comes before the words of the daemon: they say no more than that.
    const QStringList parts = error.split(COLON);
    if (std::any_of(parts.begin(), parts.end(), isUnreached))
        return {Reason::NoConnection};
    const std::optional<QString> known = knownText(error);
    return known ? Reason{Reason::Said, *known} : Reason{Reason::Unknown};
}

} // namespace

QString goingOn(const QString &sentence)
{
    QString out = sentence;
    while (out.endsWith(QLatin1Char('.')))
        out.chop(1);
    static const QRegularExpression first(QStringLiteral("^[\\p{L}\\p{N}]*"));
    const QString word = first.match(out).captured();
    static const QStringList names{QStringLiteral("Confluence"), QStringLiteral("Beeper"), QStringLiteral("Android")};
    // So does what is written in capitals.
    if (names.contains(word) || networks::isName(word) || std::any_of(word.begin() + (word.isEmpty() ? 0 : 1), word.end(), [](QChar c) { return c.isUpper(); }))
        return out;
    return out.left(1).toLower() + out.mid(1);
}

QString alone(const QString &text)
{
    return text.left(1).toUpper() + text.mid(1);
}

QString explain(const QString &error, const QString &action)
{
    qCWarning(LOG).noquote() << "[ui]" << action + QStringLiteral(":") << error;
    const Reason reason = reasonOf(error);
    const QString told = text(action);
    // Some say no more than that themselves.
    if (reason.words == told)
        return told;
    switch (reason.kind) {
    case Reason::NoService:
        return told + COLON + goingOn(text("Confluence is not running"));
    case Reason::NoConnection:
        return told + COLON + text("no connection");
    case Reason::Said:
        return told + COLON + goingOn(reason.words);
    case Reason::Unknown:
        break;
    }
    return told;
}

QString why(const QString &error)
{
    const Reason reason = reasonOf(error);
    switch (reason.kind) {
    case Reason::NoService:
        return text("Confluence is not running");
    case Reason::NoConnection: {
        // What comes before it says what was not reached: an address that
        // nobody has fails in the same way as one that is far.
        const QStringList parts = error.split(COLON);
        const auto from = std::find_if(parts.begin(), parts.end(), isUnreached);
        const std::optional<QString> what = knownText(QStringList(parts.begin(), from).join(COLON));
        return alone(what ? goingOn(*what) + COLON + text("no connection") : text("no connection"));
    }
    case Reason::Said:
        return alone(reason.words);
    case Reason::Unknown:
        break;
    }
    return {};
}

bool mayPass(const QString &error)
{
    const auto kind = reasonOf(error).kind;
    return kind == Reason::NoService || kind == Reason::NoConnection;
}
