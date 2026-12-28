// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Outgoing.h"

#include "Settings.h"
#include "Stage.h"
#include "Tests.h"
#include "Texts.h"

#include <QClipboard>
#include <QDir>
#include <QGuiApplication>
#include <QImage>
#include <QMimeData>
#include <QTemporaryDir>

using outgoing::Form;
using outgoing::Item;
using outgoing::Take;

// Files before they are sent, and on their way out.
class OutgoingTest : public QObject
{
    Q_OBJECT
    std::unique_ptr<QTemporaryDir> folder_;
    std::unique_ptr<Stage> stage_;
    std::unique_ptr<Settings> settings_;
    std::unique_ptr<Outgoing> files_;
    // Answers to successive send requests.
    QList<QJsonObject> answers_;
    qint64 time_ = 1000;

    // The first page of an Ogg file, with a table of `segments`.
    static QByteArray page(int segments, const char *codec, char channels)
    {
        QByteArray out = "OggS" + QByteArray(22, '\0') + char(segments) + QByteArray(segments, '\x13');
        return out + codec + '\x01' + channels + QByteArray(20, '\0');
    }
    QString made(const char *name, const QByteArray &content = "words") const
    {
        QFile file(folder_->filePath(name));
        if (!file.open(QIODevice::WriteOnly) || file.write(content) != content.size())
            qFatal("the test cannot write");
        return file.fileName();
    }
    QString picture(const char *name = "sea.png") const
    {
        QImage image(20, 10, QImage::Format_RGB32);
        image.fill(Qt::blue);
        const QString path = folder_->filePath(name);
        image.save(path);
        return path;
    }
    void offer(const QStringList &paths, bool asFiles = false)
    {
        QList<QUrl> urls;
        for (const QString &path : paths)
            urls.append(QUrl::fromLocalFile(path));
        files_->offer(files_->here(), urls, asFiles);
    }
    // What was sent, in a few words.
    QStringList sent() const
    {
        QStringList out;
        for (const QJsonObject &one : stage_->peer.asked("send_text"))
            out.append("text:" + one["body"].toString() + ':' + one["reply_to"].toString());
        for (const QJsonObject &one : stage_->peer.asked("send_media")) {
            const QJsonObject media = one["media"].toObject();
            out.append(media["kind"].toString() + ':' + media["path"].toString().section('/', -1) + ':' + media["caption"].toString() + ':' + media["reply_to"].toString());
        }
        return out;
    }
    void peer(const char *event, const char *old, const char *now)
    {
        stage_->peer.say({{"event", event}, {"account", "a"}, {"old", old}, {"chat", Stage::chatOf(now)}});
    }
    void replyTo(const char *id)
    {
        stage_->peer.say({{"event", "messages"}, {"account", "a"}, {"chat", "ana"},
            {"messages", QJsonArray{QJsonObject{{"account", "a"}, {"chat", "ana"}, {"id", id}, {"ts", ++time_}, {"sender_name", "Ana"}, {"content", QJsonObject{{"type", "text"}, {"body", "Hi"}}}}}}});
        QTRY_VERIFY(!stage_->chat.menuOf(id).isEmpty());
        stage_->chat.replyTo(id);
        QCOMPARE(stage_->chat.reply()["id"], id);
    }
    void start(const QStringList &features, const char *converter = "")
    {
        files_.reset();
        settings_.reset();
        stage_ = std::make_unique<Stage>(features);
        stage_->peer.answer = [this](const QString &method, const QJsonObject &) {
            if (method == "get_messages" || method == "load_older")
                return QJsonObject{{"reply", "messages"}, {"messages", QJsonArray{}}, {"more", false}};
            if ((method == "send" || method.startsWith("send_")) && !answers_.isEmpty())
                return answers_.takeFirst();
            return QJsonObject{{"reply", "ok"}};
        };
        stage_->accounts.replace({QJsonObject{{"id", "a"}, {"features", QJsonObject{{"reply_media", true}}}}});
        settings_ = std::make_unique<Settings>(&stage_->link);
        files_ = std::make_unique<Outgoing>(&stage_->chat, settings_.get(), &stage_->link);
        QObject::connect(files_.get(), &Outgoing::toast, files_.get(), [this](const QString &text) { stage_->toasts.append(text); });
        stage_->peer.say({{"event", "settings"}, {"settings", QJsonObject{}}, {"status", QJsonObject{{"voice_converter", converter}}}});
        stage_->open();
    }

private Q_SLOTS:
    void init()
    {
        answers_.clear();
        folder_ = std::make_unique<QTemporaryDir>();
        start({"settings", "transfers", "resend", "voice_guard"}, "ffmpeg");
    }
    void cleanup()
    {
        files_.reset();
        settings_.reset();
        stage_.reset();
    }

    void aVoiceMessageIsKnownByItsFirstPage()
    {
        QVERIFY(outgoing::isVoice(page(1, "OpusHead", 1)));
        QVERIFY(outgoing::isVoice(page(3, "OpusHead", 1)));
        QVERIFY(!outgoing::isVoice(page(1, "OpusHead", 2)));
        QVERIFY(!outgoing::isVoice(page(1, "\x01vorbis1", 1)));
        QVERIFY(!outgoing::isVoice(page(1, "OpusHead", 1).left(37)));
        QVERIFY(!outgoing::isVoice(page(1, "OpusHead", 1).left(20)));
        QVERIFY(!outgoing::isVoice({}));
    }

    void theKindFollowsTheTypeOfTheFile()
    {
        QCOMPARE(outgoing::kindOf("image/webp"), "image");
        QCOMPARE(outgoing::kindOf("video/mp4"), "video");
        QCOMPARE(outgoing::kindOf("audio/ogg"), "audio");
        QCOMPARE(outgoing::kindOf("application/pdf"), "file");
        QCOMPARE(outgoing::kindOf("imagery"), "file");
        const auto item = outgoing::itemOf(picture());
        QVERIFY(item && item->looks());
        QCOMPARE(item->mime, "image/png");
        QCOMPARE(outgoing::itemOf(made("notes.txt"))->kind, "file");
        QVERIFY(outgoing::itemOf(made("note.ogg", page(1, "OpusHead", 1)))->voice);
        // Neither a folder nor what is not there.
        QVERIFY(!outgoing::itemOf(folder_->path()));
        QVERIFY(!outgoing::itemOf(folder_->filePath("none")));
    }

    void theSwitchesChangeTheFormOfWhatTheyAreFor()
    {
        const auto all = [](const Form &form) {
            QStringList out;
            for (const char *kind : {"image", "video", "audio", "file"})
                out.append(outgoing::leavesAs(kind, form));
            return out;
        };
        QCOMPARE(all({}), QStringList({"image", "video", "audio", "file"}));
        QCOMPARE(all({true, false}), QStringList({"file", "file", "audio", "file"}));
        QCOMPARE(all({false, true}), QStringList({"image", "video", "voice", "file"}));
    }

    void aSoundNeedsAConverterUnlessItIsAVoiceMessageAlready()
    {
        const auto of = [](const char *kind, bool voice) { return Item{{}, kind, {}, 0, voice, false}; };
        QVERIFY(outgoing::canBeVoice({of("audio", true), of("image", false)}, false));
        QVERIFY(!outgoing::canBeVoice({of("audio", true), of("audio", false)}, false));
        QVERIFY(outgoing::canBeVoice({of("audio", false)}, true));
    }

    void wordsGoWithAPictureAndBeforeASound()
    {
        const auto step = [](const char *kind, const Form &form = {}) { return outgoing::step({"/x", kind, "m/m", 0, false, false}, " The sea ", form); };
        for (const char *kind : {"image", "video", "file"}) {
            QCOMPARE(step(kind).text, "");
            QCOMPARE(step(kind).media, (QJsonObject{{"kind", kind}, {"path", "/x"}, {"mime", "m/m"}, {"caption", "The sea"}}));
        }
        QCOMPARE(step("audio").text, "The sea");
        QVERIFY(step("audio").media.isEmpty());
        QCOMPARE(step("audio", {false, true}).text, "The sea");
        // Without words there is only the file.
        QCOMPARE(outgoing::step({"/x", "audio", "m/m", 0, false, false}, "  ", {}).media, (QJsonObject{{"kind", "audio"}, {"path", "/x"}, {"mime", "m/m"}}));
    }

    void anAddressIsNoFileAndAPictureIsWorthMoreThanItsAddress()
    {
        QCOMPARE(outgoing::take(true, false, true), Take::Files);
        QCOMPARE(outgoing::take(true, true, true), Take::Files);
        QCOMPARE(outgoing::take(false, false, true), Take::Text);
        QCOMPARE(outgoing::take(false, true, true), Take::Picture);
        QCOMPARE(outgoing::take(false, true, false), Take::Picture);
        QCOMPARE(outgoing::take({}, true, true), Take::Text);
        QCOMPARE(outgoing::take({}, true, false), Take::Picture);
        QCOMPARE(outgoing::take(false, false, false), Take::Nothing);
        QCOMPARE(outgoing::take({}, false, false), Take::Nothing);
    }

    void severalLeaveOneAfterTheOther()
    {
        QSignalSpy offered(files_.get(), &Outgoing::offered);
        replyTo("$q");
        offer({picture(), made("notes.txt"), folder_->path()});
        QCOMPARE(offered.size(), 1);
        QCOMPARE(files_->count(), 2);
        QCOMPARE(files_->name(), "ana");
        QVERIFY(files_->looks() && !files_->sounds());
        // Nothing leaves until the user says so.
        QCOMPARE(stage_->peer.asked("send_media").size(), 0);
        answers_ = {{}};
        files_->setWords("The sea");
        files_->send();
        QCOMPARE(files_->count(), 0);
        QTRY_COMPARE(sent(), QStringList({"image:sea.png:The sea:$q"}));
        QVERIFY(stage_->chat.reply().isEmpty());
        QTest::qWait(30);
        QCOMPARE(sent().size(), 1);
        stage_->peer.reply(stage_->peer.idOf("send_media"), {{"reply", "sent"}});
        QTRY_COMPARE(sent(), QStringList({"image:sea.png:The sea:$q", "file:notes.txt::"}));
        QCOMPARE(stage_->toasts, QStringList());
    }

    void twoPngsLeaveTogetherOnceAndAnswerOnce()
    {
        start({"send_files"});
        replyTo("$q");
        const QString first = picture("sea.png"), second = picture("sun.png");
        offer({first, second});
        files_->setWords("The sea");
        files_->send();
        files_->send();
        QTRY_COMPARE(stage_->peer.asked("send_files").size(), 1);
        const auto selection = stage_->peer.asked("send_files").first().value("selection").toObject();
        QCOMPARE(selection["reply_to"], "$q");
        QCOMPARE(selection["caption"], "The sea");
        QVERIFY(selection["local_id"].toString().startsWith("local-"));
        const auto items = selection["files"].toArray();
        QCOMPARE(items.size(), 2);
        QCOMPARE(items[0]["kind"], "image");
        QCOMPARE(items[0]["path"], first);
        QCOMPARE(items[1]["path"], second);
        QVERIFY(items[0]["caption"].isUndefined() && items[1]["caption"].isUndefined());
        QCOMPARE(stage_->peer.asked("send_media").size(), 0);
    }

    void aRejectedSelectionKeepsItsOptionsAndToken()
    {
        start({"send_files"});
        const QString first = picture("one.png"), last = picture("two.png");
        offer({first, made("notes.txt"), last}, true);
        files_->setWords("One");
        answers_ = {{{"reply", "error"}, {"message", "The file is too large for this network"}}};
        files_->send();
        QTRY_COMPARE(files_->count(), 3);
        QCOMPARE(files_->index(0).data(Outgoing::NameRole).toString(), "one.png");
        QCOMPARE(files_->words(), "One");
        QCOMPARE(stage_->toasts, QStringList{text("The file is too large for this network")});
        files_->send();
        QTRY_COMPARE(stage_->peer.asked("send_files").size(), 2);
        const auto sent = stage_->peer.asked("send_files");
        QCOMPARE(sent.first(), sent.last());
        const auto selection = sent.first().value("selection").toObject();
        QVERIFY(selection["as_files"].toBool());
        const auto items = selection["files"].toArray();
        QCOMPARE(items.size(), 3);
        QCOMPARE(items[0]["kind"], "image");
        QCOMPARE(items[1]["kind"], "file");
        QCOMPARE(items[2]["path"], last);
    }

    void evenALargeSelectionLeavesInOneRequest()
    {
        start({"send_files"});
        QStringList paths;
        for (int i = 0; i < 101; ++i)
            paths.append(picture(qPrintable(QString::number(i) + ".png")));
        offer(paths);
        files_->send();
        QTRY_COMPARE(stage_->peer.asked("send_files").size(), 1);
        const auto items = stage_->peer.asked("send_files").first().value("selection")["files"].toArray();
        QCOMPARE(items.size(), 101);
        QCOMPARE(items.last()["path"], paths.last());
        QCOMPARE(stage_->peer.asked("send_media").size(), 0);
    }

    void aPictureLeavesAsAFileWhenItWasChosenAsOne()
    {
        offer({picture()}, true);
        QVERIFY(files_->asFile());
        files_->send();
        QTRY_COMPARE(sent(), QStringList({"file:sea.png::"}));
    }

    void wordsOfASoundGoFirstAndAnswer()
    {
        replyTo("$q");
        offer({made("song.ogg", page(1, "OpusHead", 2))});
        QVERIFY(files_->sounds() && files_->voiceAllowed() && !files_->asVoice());
        files_->setAsVoice(true);
        files_->setWords("Listen");
        files_->send();
        QTRY_COMPARE(sent(), QStringList({"text:Listen:$q", "voice:song.ogg::"}));
    }

    void withoutAConverterOnlyAVoiceMessageIsOne()
    {
        for (const QStringList &features : {QStringList{"settings", "resend", "voice_guard"}, QStringList{"settings", "resend"}}) {
            start(features);
            offer({made("song.ogg", page(1, "OpusHead", 2))});
            QVERIFY(!files_->voiceAllowed());
            files_->setAsVoice(true);
            files_->send();
            QTRY_COMPARE(sent(), QStringList({"audio:song.ogg::"}));
            offer({made("note.ogg", page(1, "OpusHead", 1))});
            QVERIFY(files_->voiceAllowed());
        }
    }

    // What the daemon does not take is offered again, with its words and what
    // it answers.
    void whatIsNotTakenComesBack()
    {
        replyTo("$q");
        offer({picture(), made("notes.txt")});
        files_->setWords("The sea");
        answers_ = {{{"reply", "sent"}}, {{"reply", "error"}, {"message", "not now"}}};
        QSignalSpy offered(files_.get(), &Outgoing::offered);
        files_->send();
        QTRY_COMPARE(offered.size(), 1);
        // The first one left, with the words.
        QCOMPARE(files_->count(), 1);
        QCOMPARE(files_->index(0).data(Outgoing::NameRole).toString(), "notes.txt");
        QCOMPARE(files_->words(), "");
        QCOMPARE(stage_->toasts, QStringList({text("Could not send the file")}));
        files_->drop();

        replyTo("$r");
        offer({picture()});
        files_->setWords("Again");
        answers_ = {{{"reply", "error"}, {"message", "not now"}}};
        files_->send();
        QTRY_COMPARE(offered.size(), 3);
        QCOMPARE(files_->words(), "Again");
        QCOMPARE(stage_->chat.reply()["id"], "$r");
        stage_->peer.forget();
        files_->send();
        QTRY_COMPARE(sent(), QStringList({"image:sea.png:Again:$r"}));
    }

    // The user looks at other files by then: both are kept.
    void whatComesBackWaitsForWhatIsLookedAt()
    {
        offer({made("one.txt")});
        answers_ = {{}};
        files_->send();
        QTRY_COMPARE(stage_->peer.asked("send_media").size(), 1);
        offer({made("two.txt")});
        files_->setWords("Second");
        stage_->peer.reply(stage_->peer.idOf("send_media"), {{"reply", "error"}, {"message", "no"}});
        QTRY_COMPARE(stage_->toasts.size(), 1);
        QCOMPARE(files_->words(), "Second");
        QSignalSpy offered(files_.get(), &Outgoing::offered);
        files_->send();
        QTRY_COMPARE(offered.size(), 1);
        QCOMPARE(files_->index(0).data(Outgoing::NameRole).toString(), "one.txt");
    }

    void theyGoToTheChatTheyWereChosenFor()
    {
        const QVariantMap here = files_->here();
        stage_->open("other");
        files_->offer(here, {QUrl::fromLocalFile(made("notes.txt"))}, false);
        QCOMPARE(files_->name(), "ana");
        files_->send();
        QTRY_COMPARE(stage_->peer.asked("send_media").size(), 1);
        QCOMPARE(stage_->peer.asked("send_media").first()["chat"], "ana");
        // The last one that is taken out leaves nothing.
        offer({made("a.txt"), made("b.txt")});
        files_->removeAt(0);
        QCOMPARE(files_->index(0).data(Outgoing::NameRole).toString(), "b.txt");
        files_->offer(files_->here(), {QUrl::fromLocalFile(folder_->path())}, false);
        QCOMPARE(stage_->toasts, QStringList({text("Could not open the file")}));
        // What was looked at is still there.
        QCOMPARE(files_->count(), 1);
    }

    void theyGoToARenamedChatUnderItsId()
    {
        const QVariantMap here = files_->here();
        const auto rename = [this](const char *old, const char *now) {
            peer("chat_renamed", old, now);
            QTRY_COMPARE(stage_->chat.chat(), now);
        };
        files_->offer(here, {QUrl::fromLocalFile(made("a.txt")), QUrl::fromLocalFile(made("b.txt"))}, false);
        rename("ana", "otto");
        files_->send();
        QTRY_COMPARE(stage_->peer.asked("send_media").size(), 2);
        // One that was chosen before that, in a dialog that was open.
        files_->offer(here, {QUrl::fromLocalFile(made("c.txt"))}, false);
        files_->send();
        QTRY_COMPARE(stage_->peer.asked("send_media").size(), 3);
        for (const QJsonObject &one : stage_->peer.asked("send_media"))
            QCOMPARE(one["chat"], "otto");
    }

    // What they answer has another id there, or is not there any more.
    void theyAnswerWhatHasAnotherIdNow()
    {
        for (const bool there : {true, false}) {
            start({"settings", "transfers", "resend", "voice_guard"}, "ffmpeg");
            replyTo("$q");
            QVariantMap here = files_->here();
            // As it is after it went through the interface.
            QVariantMap reply = here["reply"].toMap();
            reply["message"] = reply["message"].toJsonObject().toVariantMap();
            here["reply"] = reply;
            files_->offer(here, {QUrl::fromLocalFile(made("a.txt"))}, false);
            QJsonObject answered = stage_->chat.items()[0].message;
            answered["chat"] = "otto";
            answered["id"] = "g$q";
            stage_->peer.answer = [answered, there](const QString &method, const QJsonObject &) {
                if (method == "get_messages")
                    return QJsonObject{{"reply", "messages"}, {"messages", there ? QJsonArray{answered} : QJsonArray{}}, {"more", false}};
                return QJsonObject{{"reply", method == "load_older" ? "messages" : "ok"}};
            };
            QSignalSpy followed(&stage_->chat, &Conversation::followed);
            peer("chat_renamed", "ana", "otto");
            QTRY_COMPARE(followed.size(), 1);
            QTRY_COMPARE(stage_->chat.reply()["id"].toString(), there ? "g$q" : "");
            files_->send();
            QTRY_COMPARE(sent(), QStringList({there ? "file:a.txt::g$q" : "file:a.txt::"}));
            QVERIFY(stage_->chat.reply().isEmpty());
        }
    }

    void whatIsCopiedIsOffered()
    {
        QClipboard *clipboard = QGuiApplication::clipboard();
        clipboard->setText("only words");
        QVERIFY(!files_->paste());
        clipboard->clear();
        QVERIFY(!files_->paste());
        QCOMPARE(stage_->toasts, QStringList());
        // An address is pasted by the entry.
        auto *link = new QMimeData;
        link->setUrls({QUrl("https://example.org/sea.png")});
        link->setText("https://example.org/sea.png");
        clipboard->setMimeData(link);
        QVERIFY(!files_->paste());
        auto *file = new QMimeData;
        file->setUrls({QUrl::fromLocalFile(picture())});
        clipboard->setMimeData(file);
        QVERIFY(files_->paste());
        QCOMPARE(files_->count(), 1);

        // A picture gets a file, which is gone again when it is not sent.
        QSignalSpy offered(files_.get(), &Outgoing::offered);
        QImage image(20, 10, QImage::Format_RGB32);
        image.fill(Qt::red);
        clipboard->setImage(image);
        QVERIFY(files_->paste());
        QTRY_COMPARE(offered.size(), 1);
        const QString path = files_->index(0).data(Outgoing::PathRole).toString();
        QCOMPARE(files_->index(0).data(Outgoing::NameRole).toString(), text("Photo"));
        QCOMPARE(QImage(path).size(), QSize(20, 10));
        QVERIFY(!(QFile::permissions(path) & (QFile::ReadGroup | QFile::ReadOther)));
        files_->drop();
        QVERIFY(!QFile::exists(path));
        QVERIFY(files_->paste());
        QTRY_COMPARE(offered.size(), 2);
        const QString kept = files_->index(0).data(Outgoing::PathRole).toString();
        files_->send();
        QTRY_COMPARE(stage_->peer.asked("send_media").size(), 1);
        QTest::qWait(30);
        QVERIFY(QFile::exists(kept));
        QFile::remove(kept);
    }

    void whatIsDroppedIsOfferedOrWritten()
    {
        QSignalSpy written(files_.get(), &Outgoing::written);
        QMimeData words;
        words.setText("words");
        QVERIFY(files_->takeAll(&words, true));
        QCOMPARE(written, QList<QVariantList>({{"words"}}));
        QMimeData nothing;
        nothing.setData("application/x-other", "x");
        QVERIFY(!files_->takeAll(&nothing, true));
        QCOMPARE(stage_->toasts, QStringList({text("Could not open the file")}));
        QMimeData files;
        files.setUrls({QUrl::fromLocalFile(picture()), QUrl::fromLocalFile(made("notes.txt"))});
        QVERIFY(files_->takeAll(&files, true));
        QCOMPARE(files_->count(), 2);
        stage_->chat.close();
        QVERIFY(!files_->takeAll(&files, true));
    }
};

CONFLUENCE_TEST(OutgoingTest, "outgoing")
#include "outgoing.moc"
