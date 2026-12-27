// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "SignIn.h"

#include "Accounts.h"
#include "Explain.h"
#include "Link.h"
#include "Log.h"
#include "Networks.h"
#include "Texts.h"

#include <QCoreApplication>
#include <QDateTime>
#include <QDir>
#include <QFileInfo>
#include <QProcess>
#include <QStandardPaths>

namespace {

// The helper that reaches WhatsApp inside Waydroid or Andromeda, when this
// system has one of them.
QString androidHelper()
{
    if (QStandardPaths::findExecutable(QStringLiteral("andromeda")).isEmpty() && QStandardPaths::findExecutable(QStringLiteral("waydroid")).isEmpty())
        return {};
    for (const QString &path : {QCoreApplication::applicationDirPath() + QStringLiteral("/confluence-android-link"),
             QStringLiteral("/usr/libexec/confluence/confluence-android-link")})
        if (QFileInfo::exists(path))
            return path;
    return {};
}

} // namespace

SignIn::SignIn(Link *link, Accounts *accounts, QObject *parent)
    : QObject(parent)
    , link_(link)
    , accounts_(accounts)
{
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        if (!active_ || event["event"].toString() != QLatin1String("login"))
            return;
        const qint64 flow = event["flow"].toInteger();
        if (flow_ < 0)
            early_.append({flow, event["step"].toObject()});
        else if (flow == flow_)
            take(event["step"].toObject());
    });
    // It ends with the daemon: the next one knows nothing of it.
    connect(link, &Link::upChanged, this, [this](bool up) {
        if (!up && active_)
            fail(QStringLiteral("the background service went away"));
    });
    connect(&tick_, &QTimer::timeout, this, &SignIn::count);
    copied_.setSingleShot(true);
    connect(&copied_, &QTimer::timeout, this, &SignIn::copiedChanged);
    done_.setSingleShot(true);
    connect(&done_, &QTimer::timeout, this, &SignIn::over);
}

// Where the service looks for it.
bool SignIn::artonHere() const
{
    if (qEnvironmentVariableIsSet("CONFLUENCE_DEMO_ARTON"))
        return true;
    if (qEnvironmentVariableIsSet("CONFLUENCE_ARTON"))
        return QFileInfo(qEnvironmentVariable("CONFLUENCE_ARTON")).isFile();
    for (const QString &file : {QDir::homePath() + QStringLiteral("/.local/bin/arton"), QDir::homePath() + QStringLiteral("/.local/opt/arton/arton/arton"),
             QStringLiteral("/usr/bin/arton")})
        if (QFileInfo(file).isFile())
            return true;
    return false;
}

bool SignIn::androidHere() const
{
    return !androidHelper().isEmpty();
}

QVariantList SignIn::networks() const
{
    QVariantList out;
    const auto add = [&out](const char *id, const QString &name, const QString &help) {
        out.append(QVariantMap{{"id", id}, {"name", name}, {"help", help}, {"icon", networks::iconOf(id)}, {"color", networks::colorOf(id)}});
    };
    add("whatsapp", text("WhatsApp"), text("Choose a WhatsApp connection"));
    add("telegram", text("Telegram"), text("Direct, with your phone number or a QR code"));
    add("beeper", text("Beeper"), text("Matrix with Beeper's bridges"));
    add("matrix", text("Matrix"), text("Any Matrix homeserver"));
    return out;
}

QStringList SignIn::way() const
{
    // On another device nothing is done yet, or all of it.
    if (!route_ || (step_ == QLatin1String("working") && !at_) || step_ == QLatin1String("failed") || step_ == QLatin1String("done"))
        return {};
    QStringList out;
    const QStringList steps = steps::of(*route_);
    for (const QString &step : steps)
        out.append(text(step));
    return out;
}

QString SignIn::network() const
{
    if (!route_)
        return {};
    switch (*route_) {
    case steps::Route::WhatsappQr:
    case steps::Route::WhatsappNumber:
    case steps::Route::WhatsappAndroid:
        return QStringLiteral("whatsapp");
    case steps::Route::TelegramQr:
    case steps::Route::TelegramNumber:
        return QStringLiteral("telegram");
    case steps::Route::Beeper:
        return QStringLiteral("beeper");
    case steps::Route::MatrixBrowser:
    case steps::Route::MatrixPassword:
        break;
    }
    return QStringLiteral("matrix");
}

QString SignIn::left() const
{
    return !end_ ? QString() : expired() ? text("The code has expired") : textWith("Code valid for {}", steps::countdown(seconds_));
}

void SignIn::show(const QString &step, const QString &words)
{
    step_ = step;
    words_ = words;
    Q_EMIT stepChanged();
}

void SignIn::count()
{
    const qint64 seconds = steps::left(*end_, QDateTime::currentMSecsSinceEpoch());
    if (seconds <= 0)
        tick_.stop();
    if (std::exchange(seconds_, seconds) != seconds)
        Q_EMIT leftChanged();
}

void SignIn::stopCounting()
{
    tick_.stop();
    if (std::exchange(end_, std::nullopt))
        Q_EMIT leftChanged();
}

void SignIn::prepare()
{
    leave();
    link_->request({{"method", "telegram_api"}}, this, [this](const QJsonObject &reply, const QString &error) {
        askTelegram_ = !error.isEmpty() || !reply["value"].toBool();
        Q_EMIT askTelegramChanged();
    });
}

void SignIn::begin(const QVariantMap &start, bool android)
{
    giveUp();
    QJsonObject request;
    for (auto it = start.begin(); it != start.end(); ++it)
        if (!it.value().toString().isEmpty())
            request[it.key()] = QJsonValue::fromVariant(it.value());
    linked_.clear();
    last_ = start;
    lastAndroid_ = android;
    route_ = steps::routeOf(request, android);
    at_ = route_ ? steps::at(*route_, {{"step", "working"}}) : std::nullopt;
    active_ = true;
    show(QStringLiteral("working"), text("Connecting…"));
    link_->request({{"method", "login"}, {"start", request}}, this, [this, attempt = ++attempt_](const QJsonObject &reply, const QString &error) {
        const qint64 flow = reply["flow"].toInteger(-1);
        if (attempt != attempt_ || !active_) {
            // It was given up before the daemon answered.
            if (flow >= 0)
                link_->send({{"method", "login_cancel"}, {"flow", flow}});
            return;
        }
        if (!error.isEmpty()) {
            fail(error);
            return;
        }
        flow_ = flow;
        const auto early = std::exchange(early_, {});
        for (const auto &[id, step] : early)
            if (id == flow_)
                take(step);
    });
}

void SignIn::again()
{
    if (!last_.isEmpty())
        begin(QVariantMap(last_), lastAndroid_);
}

void SignIn::take(const QJsonObject &step)
{
    const QString name = step["step"].toString();
    if (name != QLatin1String("working") && route_)
        at_ = steps::at(*route_, step);
    if (name != QLatin1String("show_pair_code"))
        stopCounting();
    if (name == QLatin1String("working")) {
        show(QStringLiteral("working"), daemonText(step["message"].toString()));
    } else if (name == QLatin1String("open_url")) {
        show(QStringLiteral("browser"), step["url"].toString());
        // What comes next, comes after that.
        if (at_)
            ++*at_;
        Q_EMIT openAddress(words_);
    } else if (name == QLatin1String("need_input")) {
        const QString prompt = step["prompt"].toString();
        field_ = steps::field(prompt);
        show(QStringLiteral("input"), daemonText(prompt));
    } else if (name == QLatin1String("show_qr")) {
        show(QStringLiteral("qr"), step["data"].toString());
    } else if (name == QLatin1String("show_pair_code")) {
        code_ = step["code"].toString();
        const QJsonValue valid = step["valid_ms"];
        end_ = valid.isDouble() ? std::optional(QDateTime::currentMSecsSinceEpoch() + valid.toInteger()) : std::nullopt;
        seconds_ = 0;
        show(QStringLiteral("code"));
        if (end_) {
            tick_.start(tickMs);
            count();
        }
        Q_EMIT leftChanged();
        // The phone app is on this very screen: no camera can read a code here,
        // so it is pasted or typed for the user.
        if (android())
            copyCode();
    } else if (name == QLatin1String("done")) {
        finish(step["account"].toString());
    } else if (name == QLatin1String("failed")) {
        fail(step["message"].toString());
    }
}

void SignIn::fail(const QString &message)
{
    active_ = false;
    stopCounting();
    // The whole of it is only for the log.
    qCWarning(LOG) << "[login] an account was not linked:" << message;
    show(QStringLiteral("failed"), why(message));
}

// Says who is there now. The daemon tells of a new account before it says that
// it is linked.
void SignIn::finish(const QString &id)
{
    active_ = false;
    last_.clear();
    linked_ = id;
    const QJsonObject account = accounts_->find(id);
    const QString label = account["label"].toString(), own = account["display_name"].toString().trimmed();
    const QString name = account.isEmpty() ? text("Linked") : own.isEmpty() ? label : own;
    account_ = {{"name", name}, {"address", label == name ? QString() : label}, {"known", !account.isEmpty()}};
    show(QStringLiteral("done"));
    done_.start(doneMs);
}

QString SignIn::takeLocked()
{
    const QJsonObject account = accounts_->find(std::exchange(linked_, {}));
    return networks::signInPage(account) == QLatin1String("beeper") && account["needs_verification"].toBool() ? account["id"].toString() : QString();
}

void SignIn::answer(const QString &typed)
{
    const QString answer = steps::answer(field_, typed);
    if (!active_ || flow_ < 0 || step_ != QLatin1String("input") || answer.isEmpty())
        return;
    show(QStringLiteral("working"), text("Connecting…"));
    link_->request({{"method", "login_input"}, {"flow", flow_}, {"text", answer}}, this, [this, attempt = attempt_](const QJsonObject &, const QString &error) {
        // Nobody waits for it any more, so nothing would come after it.
        if (attempt == attempt_ && active_ && !error.isEmpty())
            fail(error);
    });
}

bool SignIn::typed(const QString &text)
{
    if (step_ != QLatin1String("input") || !steps::goesByItself(field_, text))
        return false;
    answer(text);
    return true;
}

void SignIn::giveUp()
{
    if (active_ && flow_ >= 0)
        link_->send({{"method", "login_cancel"}, {"flow", flow_}});
    active_ = false;
    flow_ = -1;
    early_.clear();
    done_.stop();
    code_.clear();
    account_.clear();
    if (copied_.isActive()) {
        copied_.stop();
        Q_EMIT copiedChanged();
    }
    stopCounting();
}

void SignIn::leave()
{
    giveUp();
    last_.clear();
    route_.reset();
    at_.reset();
    show(QStringLiteral("idle"));
}

void SignIn::copyCode()
{
    // Shown as XXXX-XXXX, the way WhatsApp asks for it.
    Q_EMIT copy(code().join(QLatin1Char('-')));
    copied_.start(copiedMs);
    Q_EMIT copiedChanged();
}

void SignIn::runHelper(const QStringList &arguments, bool asRoot, std::function<void(bool)> done)
{
    QStringList line = arguments;
    line.prepend(androidHelper());
    if (asRoot)
        line.prepend(QStringLiteral("pkexec"));
    auto *process = new QProcess(this);
    process->setProgram(line.takeFirst());
    process->setArguments(line);
    process->setStandardOutputFile(QProcess::nullDevice());
    process->setProcessChannelMode(QProcess::ForwardedErrorChannel);
    connect(process, &QProcess::finished, this, [process, done](int code, QProcess::ExitStatus status) {
        process->deleteLater();
        done(status == QProcess::NormalExit && code == 0);
    });
    connect(process, &QProcess::errorOccurred, this, [process, done](QProcess::ProcessError error) {
        if (error != QProcess::FailedToStart)
            return;
        qCWarning(LOG) << "[login] cannot run the Android helper";
        process->deleteLater();
        done(false);
    });
    process->start();
}

void SignIn::openAndroid()
{
    runHelper({QStringLiteral("launch")}, false, [](bool) {});
}

void SignIn::typeInAndroid()
{
    if (typing_ || step_ != QLatin1String("code"))
        return;
    typing_ = true;
    Q_EMIT typingChanged();
    runHelper({QStringLiteral("type"), code_}, true, [this](bool good) {
        typing_ = false;
        Q_EMIT typingChanged();
        if (!good)
            Q_EMIT toast(text("Could not type the code; enter it by hand."));
    });
}
