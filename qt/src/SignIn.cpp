// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "SignIn.h"

#include "Link.h"
#include "Log.h"
#include "Texts.h"

#include <QCoreApplication>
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

SignIn::SignIn(Link *link, QObject *parent)
    : QObject(parent)
    , link_(link)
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
}

bool SignIn::androidHere() const
{
    return !androidHelper().isEmpty();
}

void SignIn::show(const QString &step, const QString &words)
{
    step_ = step;
    words_ = words;
    Q_EMIT stepChanged();
}

void SignIn::prepare()
{
    cancel();
    link_->request({{"method", "telegram_api"}}, this, [this](const QJsonObject &reply, const QString &error) {
        askTelegram_ = !error.isEmpty() || !reply["value"].toBool();
        Q_EMIT askTelegramChanged();
    });
}

void SignIn::begin(const QVariantMap &start)
{
    cancel();
    QJsonObject request;
    for (auto it = start.begin(); it != start.end(); ++it)
        if (!it.value().toString().isEmpty())
            request[it.key()] = QJsonValue::fromVariant(it.value());
    network_ = start["kind"].toString().section(QLatin1Char('_'), 0, 0);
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
            active_ = false;
            show(QStringLiteral("failed"), daemonText(error));
            return;
        }
        flow_ = flow;
        const auto early = std::exchange(early_, {});
        for (const auto &[id, step] : early)
            if (id == flow_)
                take(step);
    });
}

void SignIn::take(const QJsonObject &step)
{
    const QString name = step["step"].toString();
    if (name == QLatin1String("working")) {
        show(QStringLiteral("working"), daemonText(step["message"].toString()));
    } else if (name == QLatin1String("open_url")) {
        show(QStringLiteral("browser"), step["url"].toString());
        Q_EMIT openAddress(words_);
    } else if (name == QLatin1String("need_input")) {
        const QString prompt = step["prompt"].toString();
        secret_ = prompt.contains(QLatin1String("password"));
        show(QStringLiteral("input"), daemonText(prompt));
    } else if (name == QLatin1String("show_qr")) {
        show(QStringLiteral("qr"), step["data"].toString());
    } else if (name == QLatin1String("show_pair_code")) {
        // Shown as XXXX-XXXX, the way WhatsApp asks for it.
        QString code = step["code"].toString();
        if (code.size() == 8)
            code.insert(4, QLatin1Char('-'));
        show(QStringLiteral("code"), code);
        if (android_) {
            // The phone app is on this very screen: no camera can read a
            // code here, so it is pasted or typed for the user.
            Q_EMIT copy(code);
            Q_EMIT toast(text("Code copied"));
        }
    } else if (name == QLatin1String("done")) {
        active_ = false;
        show(QStringLiteral("idle"));
        Q_EMIT toast(text("Linked"));
        Q_EMIT linked();
    } else if (name == QLatin1String("failed")) {
        active_ = false;
        show(QStringLiteral("failed"), daemonText(step["message"].toString()));
    }
}

void SignIn::answer(const QString &reply)
{
    // A password is sent as it is, spaces included.
    const QString answer = secret_ ? reply : reply.trimmed();
    if (!active_ || flow_ < 0 || answer.isEmpty())
        return;
    show(QStringLiteral("working"), text("Connecting…"));
    link_->send({{"method", "login_input"}, {"flow", flow_}, {"text", answer}});
}

void SignIn::cancel()
{
    if (active_ && flow_ >= 0)
        link_->send({{"method", "login_cancel"}, {"flow", flow_}});
    active_ = false;
    flow_ = -1;
    early_.clear();
    show(QStringLiteral("idle"));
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
    runHelper({QStringLiteral("type"), QString(words_).remove(QLatin1Char('-'))}, true, [this](bool good) {
        typing_ = false;
        Q_EMIT typingChanged();
        if (!good)
            Q_EMIT toast(text("Could not type the code; enter it by hand."));
    });
}
