// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonArray>
#include <QJsonObject>
#include <QString>
#include <QStringList>

// Names, icons and colours of the networks, for accounts and for chats.
// `accounts` is the list the daemon gives.
namespace networks {

QString name(const QString &protocol);
// The name the user knows a network by: a Matrix account on Beeper's server
// is Beeper to them.
QString nameFor(const QString &protocol, const QJsonArray &accounts);
QString icon(const QString &protocol);
// The networks with a linked account, each once, in the order linked.
QStringList linked(const QJsonArray &accounts);
// The WhatsApp that runs in ARTON, which takes whole packs and no stickers by
// themselves, and the networks that do take those.
bool isNative(const QJsonObject &account);
bool hasNative(const QJsonArray &accounts);
QStringList forStickers(const QJsonArray &accounts);
// Whether the WhatsApp connection in use is the one of this account. The
// accounts of other networks have nothing to do with it.
bool uses(const QJsonObject &account, const QJsonObject &settings);

// The network of one account, by the name the user knows it by.
QString accountName(const QJsonObject &account);
// The page of `AddAccount` that links it again; empty when it has none.
QString signInPage(const QJsonObject &account);
// What to call an account beside others: its address, or "Beeper" when that
// says which one it is.
QString shortLabel(const QJsonObject &account, const QJsonArray &accounts);
// What to call one whose network says which it is: by that, or by its address
// when there are several.
QString shortName(const QJsonObject &account, const QJsonArray &accounts);

// The id a bridge reports, as the one of the table. One that is not in it
// comes back in lower case.
QString normalize(const QString &id);
// The network a conversation is on, by its id. The accounts of WhatsApp and
// Telegram have only their own; one of Matrix has those of its bridges too, and
// so has the demo account. Empty while the account is not known.
QString of(const QString &protocol, const QJsonObject &chat);
// Whether it reaches its account through a bridge of another network.
bool isBridged(const QString &protocol, const QJsonObject &chat);

// What is shown of a network by its id, also of one that is only bridged: one
// that is not in the table is named after its id. Beeper is no network and is
// not in it, but it has a mark of its own, by the id `beeper`.
QString displayName(const QString &network);
// Whether a word is the name of one of the table.
bool isName(const QString &word);
QString iconOf(const QString &network);
QString colorOf(const QString &network);
// Whether the tab of `a` goes before the one of `b`.
bool before(const QString &a, const QString &b);

} // namespace networks
