// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Accounts.h"
#include "Activation.h"
#include "Audio.h"
#include "Calls.h"
#include "ChatList.h"
#include "Conversation.h"
#include "Items.h"
#include "Library.h"
#include "Link.h"
#include "Log.h"
#include "Motion.h"
#include "Pictures.h"
#include "Shell.h"
#include "SignIn.h"
#include "StickerView.h"
#include "Texts.h"
#include "Theme.h"
#include "Tour.h"

#include <QApplication>
#include <QIcon>
#include <QQmlApplicationEngine>
#include <QQmlComponent>
#include <QQmlContext>
#include <QTimer>
#include <cstdio>

Q_LOGGING_CATEGORY(LOG, "confluence", QtInfoMsg)

namespace {

// How long a start as a service waits to be asked for a window.
constexpr int IDLE_MS = 10'000;

struct Options {
    QString account, chat;
    bool service = false;
};

// Takes the program's own options out of what Qt gets to see.
Options readOptions(int &argc, char **argv)
{
    Options options;
    int kept = 1;
    for (int i = 1; i < argc; ++i) {
        const QByteArrayView argument(argv[i]);
        if (argument == "--chat" && i + 2 < argc) {
            options.account = QString::fromLocal8Bit(argv[++i]);
            options.chat = QString::fromLocal8Bit(argv[++i]);
        } else if (argument == "--gapplication-service") {
            options.service = true;
        } else if (argument == "--version") {
            std::puts("confluence " CONFLUENCE_VERSION);
            std::exit(0);
        } else {
            argv[kept++] = argv[i];
        }
    }
    argc = kept;
    argv[argc] = nullptr;
    return options;
}

} // namespace

int main(int argc, char **argv)
{
    const Options options = readOptions(argc, argv);
    // With widgets, the file dialogs of Plasma and LXQt can be used.
    QApplication app(argc, argv);
    QApplication::setApplicationName(QStringLiteral("confluence"));
    QApplication::setApplicationDisplayName(QStringLiteral("Confluence"));
    QApplication::setApplicationVersion(QStringLiteral(CONFLUENCE_VERSION));
    QApplication::setDesktopFileName(QStringLiteral("app.confluence.Confluence"));
    QApplication::setWindowIcon(QIcon(QStringLiteral(":/icons/app.confluence.Confluence.svg")));

    Activation activation;
    if (activation.claim(options.account, options.chat) == Activation::Forwarded)
        return 0;

    Link link;
    Texts texts;
    Theme theme;
    Motion motion(&theme);
    Accounts accounts(&link);
    ChatList chats(&link, &accounts);
    Conversation chat(&link, &accounts, &chats);
    Library library(&link, &accounts);
    SignIn signIn(&link);
    Calls calls(&link);
    Recorder recorder(&chats, &chat, &calls);
    Player player;
    Shell shell(&link, &accounts, &chats, &chat, &calls);

    QObject::connect(&accounts, &Accounts::complaint, &shell, &Shell::toast);
    QObject::connect(&chat, &Conversation::toast, &shell, &Shell::toast);
    QObject::connect(&library, &Library::toast, &shell, &Shell::toast);
    QObject::connect(&calls, &Calls::toast, &shell, &Shell::toast);
    QObject::connect(&signIn, &SignIn::toast, &shell, &Shell::toast);
    QObject::connect(&signIn, &SignIn::copy, &shell, &Shell::copy);
    QObject::connect(&signIn, &SignIn::openAddress, &shell, &Shell::openAddress);
    QObject::connect(&recorder, &Recorder::failed, &shell, [&shell] { Q_EMIT shell.toast(text("Could not record audio")); });
    QObject::connect(&player, &Player::failed, &shell, [&shell] { Q_EMIT shell.toast(text("Could not play the audio")); });
    // Nothing on screen would say that the microphone is open.
    QObject::connect(&shell, &Shell::chatShownChanged, &recorder, [&shell, &recorder] {
        if (!shell.chatShown())
            recorder.keep();
    });

    constexpr const char *uri = "Confluence";
    const auto bridge = [](const char *name, auto *object) { qmlRegisterSingletonInstance(uri, 1, 0, name, object); };
    bridge("App", &shell);
    bridge("T", &texts);
    bridge("Theme", &theme);
    bridge("Motion", &motion);
    bridge("Accounts", &accounts);
    bridge("Chats", &chats);
    bridge("Chat", &chat);
    bridge("Library", &library);
    bridge("SignIn", &signIn);
    bridge("Calls", &calls);
    bridge("Recorder", &recorder);
    bridge("Player", &player);
    StickerView::setLibrary(&library);
    VideoItem::setCalls(&calls);
    qmlRegisterType<StickerView>(uri, 1, 0, "StickerView");
    qmlRegisterType<WaveformItem>(uri, 1, 0, "WaveformItem");
    qmlRegisterType<QrItem>(uri, 1, 0, "QrItem");
    qmlRegisterType<VideoItem>(uri, 1, 0, "VideoItem");

    QQmlApplicationEngine engine;
    engine.addImageProvider(QStringLiteral("picture"), new PictureProvider);
    engine.addImageProvider(QStringLiteral("icon"), new IconProvider);
    engine.loadFromModule("ConfluenceUi", "Main");
    auto *window = engine.rootObjects().isEmpty() ? nullptr : qobject_cast<QQuickWindow *>(engine.rootObjects().first());
    if (!window)
        return 1;
    shell.setWindow(window);

    const auto present = [&shell](const QString &token) {
        // Read by the window when it asks to be active.
        if (!token.isEmpty())
            qputenv("XDG_ACTIVATION_TOKEN", token.toUtf8());
        shell.present();
    };
    QObject::connect(&activation, &Activation::activated, &shell, present);
    QObject::connect(&activation, &Activation::chatRequested, &shell, &Shell::bringChat);
    QObject::connect(&activation, &Activation::actionRequested, &shell, &Shell::act);
    QObject::connect(&shell, &Shell::quitWanted, &app, &QApplication::quit, Qt::QueuedConnection);

    if (!options.chat.isEmpty())
        shell.openChat(options.account, options.chat);
    if (options.service)
        QTimer::singleShot(IDLE_MS, window, [window] {
            if (!window->isVisible())
                QApplication::quit();
        });
    else
        window->show();
    link.start();

    if (const QString script = qEnvironmentVariable("CONFLUENCE_QT_TOUR"); !script.isEmpty()) {
        shell.setSealed();
        auto *tour = new Tour(window, &app);
        engine.rootContext()->setContextProperty(QStringLiteral("tour"), tour);
        QQmlComponent component(&engine, QUrl::fromLocalFile(script));
        QObject *steps = component.create();
        if (steps) {
            steps->setParent(window);
        } else {
            qCWarning(LOG) << "[tour]" << component.errorString();
            return 1;
        }
    }
    return QApplication::exec();
}
