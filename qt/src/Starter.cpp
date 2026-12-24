// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Starter.h"

#include "Log.h"

#include <QCoreApplication>
#include <QFileInfo>
#include <QProcess>
#include <memory>

namespace {

// Where the packages put the programs.
const QString INSTALLED = QStringLiteral("/usr/bin");
const QString UNIT = QStringLiteral("confluenced.service");
// How long the unit has to bring the daemon up, and how often to look.
constexpr int LIMIT_MS = 2000, LOOK_MS = 100;

void askSystemd(QObject *owner, const QStringList &arguments, const Starter::Answer &answer)
{
    auto *process = new QProcess(owner);
    // It ends in one way only: what follows an answer is not another one.
    const auto end = [process, answer, ended = std::make_shared<bool>(false)](const std::optional<QString> &said) {
        if (std::exchange(*ended, true))
            return;
        process->deleteLater();
        answer(said);
    };
    QObject::connect(process, &QProcess::errorOccurred, process, [end](QProcess::ProcessError) { end(std::nullopt); });
    QObject::connect(process, &QProcess::finished, process, [process, end](int code, QProcess::ExitStatus status) {
        if (status == QProcess::NormalExit && code == 0)
            end(QString::fromUtf8(process->readAllStandardOutput()).trimmed());
        else
            end(std::nullopt);
    });
    QTimer::singleShot(LIMIT_MS, process, &QProcess::kill);
    process->setStandardErrorFile(QProcess::nullDevice());
    process->start(QStringLiteral("systemctl"), QStringList{QStringLiteral("--user")} + arguments, QIODevice::ReadOnly);
}

// Detached, so it outlives the window.
void run()
{
    const QString beside = QCoreApplication::applicationDirPath() + QStringLiteral("/confluenced");
    QProcess daemon;
    daemon.setProgram(QFileInfo::exists(beside) ? beside : QStringLiteral("confluenced"));
    daemon.setStandardInputFile(QProcess::nullDevice());
    if (daemon.startDetached())
        qCInfo(LOG) << "[link] started" << daemon.program();
    else
        qCWarning(LOG) << "[link] cannot start" << daemon.program();
}

} // namespace

Starter::Starter(QObject *parent)
    : Starter(QCoreApplication::applicationDirPath() == INSTALLED, [this](const QStringList &arguments, const Answer &answer) { askSystemd(this, arguments, answer); }, run, parent)
{
}

Starter::Starter(bool installed, Systemd systemd, std::function<void()> run, QObject *parent)
    : QObject(parent)
    , installed_(installed)
    , systemd_(std::move(systemd))
    , run_(std::move(run))
{
    again_.setSingleShot(true);
    again_.setInterval(LOOK_MS);
    connect(&again_, &QTimer::timeout, this, &Starter::look);
}

bool Starter::stillStarting(const std::optional<QString> &state, qint64 waitedMs)
{
    static const QStringList alive{QStringLiteral("active"), QStringLiteral("activating"), QStringLiteral("reloading")};
    return state && waitedMs < LIMIT_MS && alive.contains(*state);
}

void Starter::begin()
{
    end();
    if (!installed_) {
        run_();
        return;
    }
    asked_.start();
    systemd_({QStringLiteral("start"), UNIT}, [this, round = round_](const std::optional<QString> &answer) {
        if (round != round_)
            return;
        if (answer) {
            look();
        } else {
            qCInfo(LOG) << "[link] systemd does not start" << UNIT;
            run_();
        }
    });
}

void Starter::end()
{
    ++round_;
    again_.stop();
}

void Starter::look()
{
    systemd_({QStringLiteral("show"), QStringLiteral("--property=ActiveState"), QStringLiteral("--value"), UNIT}, [this, round = round_](const std::optional<QString> &state) {
        if (round != round_)
            return;
        if (stillStarting(state, asked_.elapsed())) {
            again_.start();
            return;
        }
        qCInfo(LOG) << "[link]" << UNIT << "did not bring the daemon up:" << state.value_or(QStringLiteral("no answer"));
        run_();
    });
}
