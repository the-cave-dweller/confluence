// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonArray>
#include <QJsonObject>
#include <QString>
#include <QStringList>

// Names and icons of the networks accounts connect to. `accounts` is the
// list the daemon gives.
namespace networks {

QString name(const QString &protocol);
// The name the user knows a network by: a Matrix account on Beeper's server
// is Beeper to them.
QString nameFor(const QString &protocol, const QJsonArray &accounts);
QString icon(const QString &protocol);
// The network a conversation is on, by its id. The accounts of WhatsApp and
// Telegram have only their own; one of Matrix has those of its bridges too, and
// so has the demo account.
QString of(const QString &protocol, const QJsonObject &chat);
// The icon of a network by its id, also of one that is only bridged.
QString iconOf(const QString &network);
// The networks with a linked account, each once, in the order linked.
QStringList linked(const QJsonArray &accounts);

} // namespace networks
