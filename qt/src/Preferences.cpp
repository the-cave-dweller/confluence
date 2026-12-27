// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Preferences.h"

#include "Accounts.h"
#include "Choices.h"
#include "Link.h"
#include "Networks.h"
#include "Settings.h"
#include "Storage.h"
#include "Texts.h"

namespace {

QString standingName(pages::Sheet::Standing standing)
{
    switch (standing) {
    case pages::Sheet::Away:
        return QStringLiteral("away");
    case pages::Sheet::Older:
        return QStringLiteral("older");
    case pages::Sheet::Waiting:
        return QStringLiteral("waiting");
    default:
        return QStringLiteral("rows");
    }
}

QVariantMap lampOf(const Lamp &lamp)
{
    return {{"light", lamp.light}, {"word", lamp.word}};
}

} // namespace

Preferences::Preferences(Link *link, Accounts *accounts, Settings *settings, Storage *storage, QObject *parent)
    : QObject(parent)
    , link_(link)
    , accounts_(accounts)
    , settings_(settings)
    , storage_(storage)
{
    const auto told = [this] {
        shown_.reset();
        Q_EMIT changed();
    };
    connect(link, &Link::upChanged, this, [this, told] {
        looking_ = false;
        ++turn_;
        setReplaceable(false);
        told();
    });
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        if (looking_ && event["event"].toString() == QLatin1String("call"))
            lookForCalls();
    });
    connect(link, &Link::greeted, this, told);
    connect(accounts, &Accounts::changed, this, told);
    connect(settings, &Settings::changed, this, told);
    connect(storage, &Storage::changed, this, told);
}

pages::Facts Preferences::facts() const
{
    static const bool everyRow = qgetenv("CONFLUENCE_SHOW_ALL_ROWS") == "1";
    return {link_->features(), settings_->raw(), accounts_->raw(), storage_->usage(), everyRow, cameras_ ? std::optional(cameras_->size()) : std::nullopt};
}

const Preferences::Shown &Preferences::shown() const
{
    if (shown_)
        return *shown_;
    const pages::Facts facts = this->facts();
    Shown now;
    now.pages = pages::offered(facts);
    for (const QString &id : pages::ids()) {
        const pages::Sheet sheet = pages::sheet(id, facts);
        now.about.insert(id, QVariantMap{{"title", pages::title(id)}, {"icon", pages::icon(id)}, {"summary", pages::summary(id, facts)}, {"standing", standingName(sheet.standing)}});
        for (const pages::Line &line : sheet.lines)
            now.rows.insert(line.row, row(line, facts.settings));
    }
    for (const QJsonValue &value : facts.accounts) {
        const QString id = value["id"].toString();
        now.accountIds.append(id);
        now.accounts.insert(id, account(value.toObject(), facts));
    }
    shown_ = now;
    return *shown_;
}

QVariantMap Preferences::row(const pages::Line &line, const QJsonObject &settings) const
{
    QVariantMap out{{"note", line.note}, {"greyed", line.greyed}};
    const QJsonValue value = pages::value(line.row, settings);
    if (value.isObject()) {
        out.insert(QStringLiteral("summary"), pages::ruleSummary(value.toObject()));
        return out;
    }
    const bool ofCamera = line.row == QLatin1String("calls.camera");
    const QList<choices::Way> ways = ofCamera ? choices::cameras(cameras_, value) : choices::of(line.row, value);
    if (ways.isEmpty()) {
        out.insert(QStringLiteral("on"), value.toBool());
        return out;
    }
    QVariantList all;
    for (const choices::Way &way : ways)
        all.append(QVariantMap{{"value", way.value.toVariant()}, {"title", way.title}});
    // Nobody chose a camera yet.
    out.insert(QStringLiteral("value"), ofCamera ? value.toString(QStringLiteral("last")) : value.toVariant());
    out.insert(QStringLiteral("ways"), all);
    return out;
}

QVariantMap Preferences::account(const QJsonObject &account, const pages::Facts &facts) const
{
    const QString id = account["id"].toString(), name = account["display_name"].toString(), network = networks::accountName(account);
    const bool inactive = account["protocol"].toString() == "whatsapp" && facts.settings["accounts"]["whatsapp"].toString() != "bridge";
    const bool paused = inactive || !pages::connects(id, facts.settings);
    QVariantMap out = lampOf(Lamp::of(account, paused));
    out.insert("inactive",inactive);
    out.insert({{"name", name.isEmpty() ? network : name}, {"address", account["label"].toString()}, {"network", network}, {"icon", networks::icon(account["protocol"].toString())},
        {"color", networks::colorOf(account["protocol"].toString())}, {"signIn", networks::signInPage(account)}});
    if (account["state"]["state"].toString() == QLatin1String("error"))
        out.insert(QStringLiteral("problem"), daemonText(account["state"]["message"].toString()));
    QVariantList behind;
    const QJsonArray bridges = account["bridges"].toArray();
    for (const QJsonValue &value : bridges) {
        const QJsonObject bridge = value.toObject();
        const QString of = networks::normalize(bridge["network"].toString());
        const Lamp lamp = Lamp::ofBridge(bridge, account, paused);
        QVariantMap one = lampOf(lamp);
        // What the bridge says of it is not in any table.
        one.insert({{"name", networks::displayName(of)}, {"icon", networks::iconOf(of)}, {"color", networks::colorOf(of)},
            {"detail", lamp.light == QLatin1String("failed") ? bridge["detail"].toString() : QString()}});
        behind.append(one);
    }
    out.insert(QStringLiteral("networks"), behind);
    QVariantMap rows;
    const QList<pages::Line> lines = pages::account(id, facts);
    for (const pages::Line &line : lines)
        rows.insert(line.row, row(line, facts.settings));
    out.insert(QStringLiteral("rows"), rows);
    return out;
}

QVariantMap Preferences::question(const QString &row, const QVariant &chosen) const
{
    const choices::Question question = choices::question(row, pages::value(row, settings_->raw()), QJsonValue::fromVariant(chosen));
    return {{"title", question.title}, {"text", question.text}};
}

void Preferences::askForCalls(const std::function<void(bool none)> &done)
{
    setReplaceable(false);
    link_->request({{"method", "list_calls"}}, this, [this, done, turn = ++turn_](const QJsonObject &reply, const QString &error) {
        // Whoever asked later knows better.
        if (turn == turn_)
            done(error.isEmpty() && reply["calls"].toArray().isEmpty());
    });
}

void Preferences::lookForCameras()
{
    cameras::list(this, [this](const QList<Camera> &cameras) {
        if (cameras_ == cameras)
            return;
        cameras_ = cameras;
        shown_.reset();
        Q_EMIT changed();
    });
}

void Preferences::lookForCalls()
{
    looking_ = true;
    askForCalls([this](bool none) { setReplaceable(none); });
}

// It may be a while since the button could be pressed.
void Preferences::replaceDaemon()
{
    askForCalls([this](bool none) {
        if (none)
            link_->replace();
    });
}

void Preferences::setReplaceable(bool replaceable)
{
    if (replaceable == replaceable_)
        return;
    replaceable_ = replaceable;
    Q_EMIT replaceableChanged();
}
