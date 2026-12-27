// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "OfficialView.h"
#include "Accounts.h"
#include "Activation.h"
#include "Adding.h"
#include "Audio.h"
#include "Backdrop.h"
#include "Background.h"
#include "Calls.h"
#include "Cast.h"
#include "ChatList.h"
#include "ChatMenu.h"
#include "Conversation.h"
#include "Details.h"
#include "EmojiView.h"
#include "EnterKey.h"
#include "Everywhere.h"
#include "Film.h"
#include "Found.h"
#include "Gallery.h"
#include "Hover.h"
#include "Items.h"
#include "Library.h"
#include "Link.h"
#include "Log.h"
#include "Motion.h"
#include "Mpris.h"
#include "NewChat.h"
#include "Outgoing.h"
#include "Paths.h"
#include "PhoneNumber.h"
#include "Pictures.h"
#include "Player.h"
#include "Preferences.h"
#include "Reel.h"
#include "SeekLine.h"
#include "Settings.h"
#include "Shell.h"
#include "SignIn.h"
#include "StickerView.h"
#include "Storage.h"
#include "Swipe.h"
#include "Targets.h"
#include "Texts.h"
#include "Theme.h"
#include "Tour.h"
#include "Transfers.h"
#include "WindowFile.h"

#include <QApplication>
#include <QIcon>
#include <QNetworkInformation>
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

// Tells whether the connection is paid by what goes over it, where Qt can.
void watchMetered(Settings &settings)
{
    if (!QNetworkInformation::loadBackendByFeatures(QNetworkInformation::Feature::Metered))
        return;
    const auto *network = QNetworkInformation::instance();
    settings.setMetered(network->isMetered());
    QObject::connect(network, &QNetworkInformation::isMeteredChanged, &settings, &Settings::setMetered);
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
    Cast cast;
    Accounts accounts(&link);
    Settings settings(&link);
    ChatList chats(&link, &accounts, &settings);
    Transfers transfers(&link);
    Conversation chat(&link, &accounts, &chats, &transfers);
    Gallery gallery(&link, &chat);
    Shared shared(&link, &chat);
    Found found(&link, &chat);
    Targets targets(&chats, &accounts);
    ChatActs chatActs(&link, &accounts, &chats);
    ChatDetails chatDetails(&link, &accounts, &chats, &chat, &chatActs);
    Adding adding(&link, &chat);
    Everywhere everywhere(&link, &accounts, &chats);
    NewChat newChat(&link, &accounts, &chats, &settings);
    Outgoing outgoing(&chat, &settings, &link);
    Library library(&link, &accounts, &settings);
    SignIn signIn(&link, &accounts);
    Calls calls(&link, &accounts, &chats, &settings);
    Recorder recorder(&chats, &chat, &calls);
    Player player(&link, &chat, &settings, &calls, &recorder);
    Shell shell(&link, &accounts, &settings, &chats, &chat, &calls);
    Storage storage(&link, &accounts, &chats);
    Preferences preferences(&link, &accounts, &settings, &storage);
    Swipe swipe;
    PhoneNumber phoneNumber;
    Hover hover;
    // Each interface has a file of its own: a draft is what one window was
    // writing.
    chat.keepDraftsIn(paths::stateDir() + QStringLiteral("/drafts-qt.json"));
    QObject::connect(&app, &QApplication::aboutToQuit, &chat, [&chat, &recorder] {
        recorder.finish();
        chat.writeDrafts();
    });

    const auto say = [&shell](const QString &text) { Q_EMIT shell.toast(text); };
    QObject::connect(&accounts, &Accounts::complaint, &shell, say);
    QObject::connect(&chat, &Conversation::toast, &shell, say);
    QObject::connect(&chat, &Conversation::failed, &shell, &Shell::tell);
    QObject::connect(&library, &Library::toast, &shell, say);
    QObject::connect(&calls, &Calls::toast, &shell, &Shell::toast);
    QObject::connect(&signIn, &SignIn::toast, &shell, say);
    QObject::connect(&settings, &Settings::toast, &shell, say);
    QObject::connect(&storage, &Storage::toast, &shell, say);
    QObject::connect(&signIn, &SignIn::copy, &shell, &Shell::copy);
    QObject::connect(&signIn, &SignIn::openAddress, &shell, &Shell::openAddress);
    QObject::connect(&recorder, &Recorder::toast, &shell, say);
    QObject::connect(&player, &Player::toast, &shell, say);
    QObject::connect(&shared, &Shared::toast, &shell, say);
    QObject::connect(&found, &Found::toast, &shell, say);
    QObject::connect(&chatActs, &ChatActs::failed, &shell, &Shell::tell);
    QObject::connect(&chatDetails, &ChatDetails::toast, &shell, say);
    QObject::connect(&adding, &Adding::toast, &shell, say);
    QObject::connect(&everywhere, &Everywhere::toast, &shell, say);
    QObject::connect(&newChat, &NewChat::toast, &shell, say);
    QObject::connect(&outgoing, &Outgoing::toast, &shell, say);
    // The other side is told that a voice message is on its way.
    QObject::connect(&recorder, &Recorder::changed, &chat, [&chat, &recorder] { chat.recording(recorder.active()); });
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
    bridge("Cast", &cast);
    bridge("Accounts", &accounts);
    bridge("Chats", &chats);
    bridge("Chat", &chat);
    bridge("Library", &library);
    bridge("SignIn", &signIn);
    bridge("Calls", &calls);
    bridge("Recorder", &recorder);
    bridge("Player", &player);
    bridge("Settings", &settings);
    bridge("Preferences", &preferences);
    bridge("Storage", &storage);
    bridge("Gallery", &gallery);
    bridge("Shared", &shared);
    bridge("Found", &found);
    bridge("Targets", &targets);
    bridge("Outgoing", &outgoing);
    bridge("ChatActs", &chatActs);
    bridge("ChatInfo", &chatDetails);
    bridge("Adding", &adding);
    bridge("Everywhere", &everywhere);
    bridge("NewChat", &newChat);
    bridge("Swipe", &swipe);
    bridge("PhoneNumber", &phoneNumber);
    bridge("Hover", &hover);
    StickerView::setLibrary(&library);
    VideoItem::setCalls(&calls);
    DropSpot::setOutgoing(&outgoing);
    EnterKey::setSettings(&settings);
    qmlRegisterUncreatableType<MediaList>(uri, 1, 0, "MediaList", QStringLiteral("Shared has them"));
    qmlRegisterUncreatableType<MemberList>(uri, 1, 0, "MemberList", QStringLiteral("ChatInfo has them"));
    qmlRegisterUncreatableType<People>(uri, 1, 0, "People", QStringLiteral("NewChat has them"));
    qmlRegisterUncreatableType<Rows>(uri, 1, 0, "KeyedRows", QStringLiteral("StickerView has them"));
    qmlRegisterType<StickerView>(uri, 1, 0, "StickerView");
    qmlRegisterType<OfficialView>(uri, 1, 0, "OfficialView");
    qmlRegisterType<EmojiView>(uri, 1, 0, "EmojiView");
    qmlRegisterType<DropSpot>(uri, 1, 0, "DropSpot");
    qmlRegisterType<EnterKey>(uri, 1, 0, "EnterKey");
    qmlRegisterType<SeekLine>(uri, 1, 0, "SeekLine");
    qmlRegisterType<DashesItem>(uri, 1, 0, "DashesItem");
    qmlRegisterType<RingItem>(uri, 1, 0, "RingItem");
    qmlRegisterType<TailItem>(uri, 1, 0, "Tail");
    qmlRegisterType<FilmItem>(uri, 1, 0, "FilmItem");
    qmlRegisterType<QrItem>(uri, 1, 0, "QrItem");
    qmlRegisterType<ReelItem>(uri, 1, 0, "ReelItem");
    qmlRegisterType<VideoItem>(uri, 1, 0, "VideoItem");

    QQmlApplicationEngine engine;
    engine.addImageProvider(QStringLiteral("picture"), new PictureProvider);
    engine.addImageProvider(QStringLiteral("icon"), new IconProvider);
    engine.addImageProvider(QStringLiteral("pattern"), new PatternProvider);
    engine.loadFromModule("ConfluenceUi", "Main");
    auto *window = engine.rootObjects().isEmpty() ? nullptr : qobject_cast<QQuickWindow *>(engine.rootObjects().first());
    if (!window)
        return 1;
    shell.setWindow(window);
    WindowKeeper keeper(window, WindowSize::file());
    QObject::connect(&app, &QApplication::aboutToQuit, &keeper, &WindowKeeper::keep);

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

    const Mpris mpris(&player);
    QObject::connect(&mpris, &Mpris::raised, &shell, &Shell::present);
    const Background background(window, &player, &calls);
    QObject::connect(&background, &Background::hidden, &recorder, &Recorder::keep);
    QObject::connect(&background, &Background::hidden, &keeper, &WindowKeeper::keep);
    QObject::connect(&background, &Background::over, &app, &QApplication::quit, Qt::QueuedConnection);

    if (!options.chat.isEmpty())
        shell.openChat(options.account, options.chat);
    if (options.service)
        QTimer::singleShot(IDLE_MS, window, [window, &player] {
            if (!window->isVisible() && !player.playing())
                QApplication::quit();
        });
    else
        keeper.show();
    watchMetered(settings);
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
