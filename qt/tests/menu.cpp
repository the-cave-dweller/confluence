// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Media.h"
#include "MessageMenu.h"
#include "Messages.h"
#include "OneFile.h"
#include "Paths.h"
#include "Tests.h"
#include "Texts.h"

#include <QDir>
#include <QFileInfo>
#include <QTemporaryDir>

// What can be done with a message, and with its file.
class MenuTest : public QObject
{
    Q_OBJECT
    static constexpr qint64 TIME = 1'766'500'000'000;
    static QJsonObject message(const QJsonObject &with = {})
    {
        QJsonObject out{{"id", "$m"}, {"ts", TIME}, {"outgoing", true}, {"status", "sent"}, {"content", QJsonObject{{"type", "text"}, {"body", "Hello"}}}};
        for (auto it = with.begin(); it != with.end(); ++it)
            out[it.key()] = it.value();
        return out;
    }
    static QJsonObject mediaOf(const char *kind, QJsonObject content = {}, QJsonObject with = {})
    {
        content["type"] = "media";
        content["kind"] = kind;
        with["content"] = content;
        return message(with);
    }
    static menu::Gates all() { return {true, true, true, true, true, true, true, true, true}; }
    // The names of what is offered, one after the other.
    static QString offered(const QJsonObject &message, const menu::Gates &may = all())
    {
        QStringList out;
        for (const menu::Entry entry : menu::entries(message, may))
            out.append(menu::name(entry));
        return out.join(QLatin1Char(' '));
    }
    static QStringList linesOf(const QJsonObject &message)
    {
        QStringList out;
        for (const menu::Line &line : menu::details(message))
            out.append(line.name + QLatin1Char('=') + line.value);
        return out;
    }

private Q_SLOTS:
    void aTextHasWhatCanBeDoneWithIt()
    {
        QCOMPARE(offered(message()), "reply copy forward edit details delete");
        QCOMPARE(offered(message({{"outgoing", false}})), "reply copy forward details delete");
        QVERIFY(menu::canReact(message()));
        QVERIFY(!menu::deletesAtOnce(message()));
    }

    void eachEntryHasItsGate()
    {
        QCOMPARE(offered(message(), {}), "copy details");
        const auto without = [this](bool menu::Gates::*gate, const QJsonObject &message) {
            menu::Gates may = all();
            may.*gate = false;
            return offered(message, may);
        };
        QCOMPARE(without(&menu::Gates::edit, message()), "reply copy forward details");
        QCOMPARE(without(&menu::Gates::edits, message()), "reply copy forward details delete");
        QCOMPARE(without(&menu::Gates::forward, message()), "reply copy edit details delete");
        // In a group that was left nothing can be written.
        QCOMPARE(without(&menu::Gates::writes, message()), "copy forward details delete");
        const QJsonObject picture = mediaOf("image");
        QCOMPARE(offered(picture), "reply forward save open-with keep drop details delete");
        QCOMPARE(without(&menu::Gates::storage, picture), "reply forward save open-with keep details delete");
        QCOMPARE(without(&menu::Gates::ours, picture), "reply forward save open-with keep details delete");
        QCOMPARE(without(&menu::Gates::keeps, picture), "reply forward save open-with drop details delete");
        QCOMPARE(without(&menu::Gates::file, picture), "reply forward keep details delete");
        QCOMPARE(offered(message({{"no_forward", true}})), "reply copy edit details delete");
    }

    void mediaHaveTheirFileAndNoEditing()
    {
        QCOMPARE(offered(mediaOf("video", {{"caption", "The sea"}})), "reply copy forward save open-with drop details delete");
        QCOMPARE(offered(mediaOf("voice")), "reply forward save open-with drop details delete");
        QCOMPARE(offered(mediaOf("sticker", {{"mime", "image/webp"}})), "reply forward save open-with keep drop details delete");
        // One in a format that is not drawn here cannot be kept.
        QCOMPARE(offered(mediaOf("sticker", {{"mime", "application/x-tgsticker"}})), "reply forward save open-with drop details delete");
    }

    void oneThatFailedCanBeSentAgainCopiedAndDeleted()
    {
        const QJsonObject failed{{"id", "local-1"}, {"status", "failed"}, {"send", QJsonObject{{"phase", "failed"}, {"retry", true}}}};
        QCOMPARE(offered(message(failed)), "retry copy details delete");
        QCOMPARE(offered(mediaOf("voice", {}, failed)), "retry as-audio save open-with details delete");
        QCOMPARE(offered(mediaOf("audio", {}, failed)), "retry save open-with details delete");
        QVERIFY(menu::deletesAtOnce(message(failed)) && !menu::canReact(message(failed)));
        // One more try is of no use, or the daemon knows of none.
        QJsonObject final = failed;
        final["send"] = QJsonObject{{"phase", "failed"}, {"retry", false}};
        QCOMPARE(offered(message(final)), "copy details delete");
        menu::Gates may = all();
        may.resend = false;
        QCOMPARE(offered(message(failed), may), "copy details delete");
        // It has a name on the network: it cannot be sent again.
        QCOMPARE(offered(message({{"status", "failed"}})), "reply copy forward edit details delete");
    }

    void oneThatWaitsCanBeDeletedAndOneThatIsLeavingCannot()
    {
        const auto held = [this](const char *phase) { return message({{"id", "local-1"}, {"status", "pending"}, {"send", QJsonObject{{"phase", phase}}}}); };
        QCOMPARE(offered(held("waiting")), "copy details delete");
        QVERIFY(menu::deletesAtOnce(held("waiting")));
        QCOMPARE(offered(held("sending")), "copy details");
        QCOMPARE(offered(held("uploading")), "copy details");
        QVERIFY(!menu::deletesAtOnce(held("sending")));
    }

    void whatIsProtectedIsOnlyLookedAt()
    {
        const QJsonObject shut{{"protected", true}};
        QCOMPARE(offered(message(shut)), "reply edit details delete");
        QCOMPARE(offered(mediaOf("image", {{"caption", "Hush"}}, shut)), "reply drop details delete");
    }

    void whatIsToBeLookedAtOnceDoesNotLeave()
    {
        QCOMPARE(offered(mediaOf("image", {{"view_once", true}})), "reply drop details delete");
    }

    void aDeletedMessageAndAServiceLineHaveNoMenu()
    {
        for (const char *type : {"deleted", "notice", "call"}) {
            const QJsonObject one = message({{"content", QJsonObject{{"type", type}}}});
            QCOMPARE(offered(one), "");
            QVERIFY(!menu::canReact(one));
        }
        QCOMPARE(offered(message({{"content", QJsonObject{{"type", "unsupported"}}}})), "reply details delete");
    }

    void detailsTellTheStateTheTimeAndTheFile()
    {
        const QString when = messages::dateText(QDateTime::fromMSecsSinceEpoch(TIME).date()) + QDateTime::fromMSecsSinceEpoch(TIME).toString(", HH:mm:ss");
        const auto state = [&](const QJsonObject &with) { return linesOf(message(with)).first().chopped(when.size() + 1); };
        QCOMPARE(linesOf(message()), QStringList{text("Sent") + '=' + when});
        QCOMPARE(state({{"status", "delivered"}}), text("Delivered"));
        QCOMPARE(state({{"status", "read"}}), text("Read"));
        QCOMPARE(state({{"status", "failed"}}), text("Not sent"));
        QCOMPARE(state({{"status", "pending"}}), text("Sending"));
        QCOMPARE(state({{"status", "pending"}, {"send", QJsonObject{{"phase", "waiting"}}}}), text("Not sent"));
        QCOMPARE(state({{"outgoing", false}, {"status", "read"}}), text("Received"));
        QCOMPARE(linesOf(mediaOf("file", {{"file_name", "plan.pdf"}, {"size", 1200}})),
            QStringList({text("Sent") + '=' + when, text("File") + "=plan.pdf", text("Size") + '=' + media::sizeText(1200)}));
    }

    void onlyFilesTheDaemonKeepsAreItsOwn()
    {
        const QTemporaryDir other;
        const QString media = paths::cacheDir() + "/media/demo";
        QVERIFY(QDir().mkpath(media));
        const auto made = [](const QString &path) {
            QFile file(path);
            return file.open(QIODevice::WriteOnly) && file.write("x") == 1 ? path : QString();
        };
        const QString kept = made(media + "/a.jpg"), own = made(other.filePath("a.jpg"));
        QVERIFY(onefile::isOurs(kept));
        QVERIFY(!onefile::isOurs(own));
        QVERIFY(!onefile::isOurs(media + "/gone.jpg"));
        QVERIFY(!onefile::isOurs(QString()));
        // By where it really is.
        QVERIFY(!onefile::isOurs(media + "/../../media-other/a.jpg"));
        QVERIFY(QFile::link(own, media + "/link.jpg"));
        QVERIFY(!onefile::isOurs(media + "/link.jpg"));
        QVERIFY(QDir(paths::cacheDir()).removeRecursively());
    }

    void aCopyHasTheNameOfTheFileOrOneThatSaysWhatItIs()
    {
        const auto name = [](const char *own) { return onefile::copyName(mediaOf("image", {{"file_name", own}, {"path", "/cache/x1.jpg"}})); };
        QCOMPARE(name("sea.jpg"), "sea.jpg");
        QCOMPARE(name("../../etc/passwd"), ".._.._etc_passwd");
        const QString when = QDateTime::fromMSecsSinceEpoch(TIME).toString("yyyy-MM-dd HH.mm.ss");
        for (const char *empty : {"", "..", " . "})
            QCOMPARE(name(empty), text("Photo") + ' ' + when + ".jpg");
        QCOMPARE(onefile::copyName(mediaOf("voice")), text("Voice message") + ' ' + when);
    }

    void aCopyIsAllThereOrNotAtAll()
    {
        const QTemporaryDir folder;
        QFile from(folder.filePath("from"));
        const QByteArray content(700'000, 'x');
        QVERIFY(from.open(QIODevice::WriteOnly) && from.write(content) == content.size());
        from.close();
        const auto read = [&folder](const char *name) {
            QFile file(folder.filePath(name));
            return file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray();
        };
        QVERIFY(onefile::copy(from.fileName(), folder.filePath("to")));
        QCOMPARE(read("to"), content);
        // Over itself nothing happens to it.
        QVERIFY(onefile::copy(from.fileName(), from.fileName()));
        QCOMPARE(read("from"), content);
        // What was there stays when there is nothing to copy.
        QVERIFY(!onefile::copy(folder.filePath("none"), folder.filePath("to")));
        QCOMPARE(read("to"), content);
        QVERIFY(!onefile::copy(from.fileName(), folder.filePath("no/such/folder")));
    }
};

CONFLUENCE_TEST(MenuTest, "menu")
#include "menu.moc"
