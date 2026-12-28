// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Outgoing.h"

#include "Conversation.h"
#include "Link.h"
#include "Log.h"
#include "Media.h"
#include "Paths.h"
#include "Settings.h"
#include "Texts.h"

#include <QClipboard>
#include <QCoreApplication>
#include <QDateTime>
#include <QFileInfo>
#include <QGuiApplication>
#include <QImage>
#include <QJsonArray>
#include <QMimeData>
#include <QMimeDatabase>
#include <QPointer>
#include <QThreadPool>
#include <QUuid>
#include <algorithm>

std::optional<outgoing::Item> outgoing::itemOf(const QString &path)
{
    const QFileInfo about(path);
    QFile file(path);
    if (path.isEmpty() || !about.isFile() || !file.open(QIODevice::ReadOnly))
        return {};
    Item item;
    item.path = about.absoluteFilePath();
    item.mime = QMimeDatabase().mimeTypeForFile(about).name();
    item.kind = kindOf(item.mime);
    item.size = about.size();
    item.voice = item.kind == QLatin1String("audio") && isVoice(file.read(512));
    return item;
}

QString outgoing::kindOf(const QString &mime)
{
    const QString family = mime.section(QLatin1Char('/'), 0, 0);
    const bool known = family == QLatin1String("image") || family == QLatin1String("video") || family == QLatin1String("audio");
    return known ? family : QStringLiteral("file");
}

bool outgoing::isVoice(const QByteArray &head)
{
    // The first page has the header of the codec alone: after the table of its
    // segments, a mark, a version and the channels.
    if (!head.startsWith("OggS") || head.size() < 27)
        return false;
    const qsizetype codec = 27 + quint8(head[26]);
    return head.mid(codec, 8) == "OpusHead" && head.size() > codec + 9 && head[codec + 9] == 1;
}

QString outgoing::leavesAs(const QString &kind, const Form &form)
{
    if (form.asFile && (kind == QLatin1String("image") || kind == QLatin1String("video")))
        return QStringLiteral("file");
    if (form.asVoice && kind == QLatin1String("audio"))
        return QStringLiteral("voice");
    return kind;
}

bool outgoing::canBeVoice(const QList<Item> &items, bool converts)
{
    return std::all_of(items.begin(), items.end(), [converts](const Item &item) { return item.kind != QLatin1String("audio") || converts || item.voice; });
}

outgoing::Step outgoing::step(const Item &item, const QString &words, const Form &form)
{
    const QString kind = leavesAs(item.kind, form), said = words.trimmed();
    if (!said.isEmpty() && (kind == QLatin1String("audio") || kind == QLatin1String("voice")))
        return {said, {}};
    QJsonObject media{{"kind", kind}, {"path", item.path}, {"mime", item.mime}};
    if (!said.isEmpty())
        media["caption"] = said;
    return {{}, media};
}

outgoing::Take outgoing::take(std::optional<bool> files, bool picture, bool text)
{
    if (files && *files)
        return Take::Files;
    // The text is its address then.
    if (files && picture)
        return Take::Picture;
    // What is a text and a picture at once, as the cells of a table are, was
    // copied for the text.
    if (text)
        return Take::Text;
    return picture ? Take::Picture : Take::Nothing;
}

Outgoing::Outgoing(Conversation *chat, Settings *settings, Link *link, QObject *parent)
    : QAbstractListModel(parent)
    , chat_(chat)
    , settings_(settings)
    , link_(link)
{
    connect(settings, &Settings::changed, this, &Outgoing::changed);
}

Outgoing::~Outgoing()
{
    if (now_)
        waiting_.append(now_);
    for (const Held &batch : std::as_const(waiting_))
        for (const outgoing::Item &item : std::as_const(batch->items))
            discard(item);
}

// The file of a picture that is not sent is of no use to anybody.
void Outgoing::discard(const outgoing::Item &item)
{
    if (item.made)
        QFile::remove(item.path);
}

QVariantMap Outgoing::here() const
{
    if (!chat_->isOpen() || !chat_->writes())
        return {};
    return {{"account", chat_->account()}, {"chat", chat_->chat()}, {"name", chat_->name()}, {"reply", chat_->reply()}};
}

Outgoing::Held Outgoing::batchTo(const QVariantMap &to)
{
    auto batch = std::make_shared<Batch>();
    batch->to = {to["account"].toString(), to["chat"].toString()};
    batch->name = to["name"].toString();
    batch->localId = QStringLiteral("local-") + QUuid::createUuid().toString(QUuid::WithoutBraces);
    batch->reply = to["reply"].toMap();
    return batch;
}

void Outgoing::offer(const QVariantMap &to, const QList<QUrl> &files, bool asFiles)
{
    if (to["chat"].toString().isEmpty())
        return;
    const Held batch = batchTo(to);
    batch->form.asFile = asFiles;
    for (const QUrl &file : files)
        if (const auto item = outgoing::itemOf(file.toLocalFile()))
            batch->items.append(*item);
    show(batch);
}

void Outgoing::show(const Held &batch)
{
    if (batch->items.isEmpty()) {
        Q_EMIT toast(text("Could not open the file"));
        return;
    }
    // What was looked at before is what the user went on from.
    drop();
    beginResetModel();
    now_ = batch;
    waiting_.removeOne(batch);
    endResetModel();
    Q_EMIT changed();
    Q_EMIT offered();
}

bool Outgoing::paste()
{
    const QMimeData *copied = QGuiApplication::clipboard()->mimeData();
    return copied && takeAll(copied, false);
}

bool Outgoing::canPaste() const
{
    const QMimeData *copied = QGuiApplication::clipboard()->mimeData();
    const outgoing::Take what = copied ? takeOf(copied) : outgoing::Take::Nothing;
    return what == outgoing::Take::Files || what == outgoing::Take::Picture;
}

outgoing::Take Outgoing::takeOf(const QMimeData *data)
{
    std::optional<bool> files;
    if (data->hasUrls()) {
        const QList<QUrl> urls = data->urls();
        files = std::any_of(urls.begin(), urls.end(), [](const QUrl &url) { return url.isLocalFile(); });
    }
    return outgoing::take(files, data->hasImage(), data->hasText());
}

bool Outgoing::takeAll(const QMimeData *data, bool dropped)
{
    const QVariantMap to = here();
    if (to.isEmpty())
        return false;
    switch (takeOf(data)) {
    case outgoing::Take::Files:
        offer(to, data->urls(), false);
        return true;
    case outgoing::Take::Picture:
        if (const auto picture = qvariant_cast<QImage>(data->imageData()); !picture.isNull()) {
            takePicture(batchTo(to), picture);
            return true;
        }
        // It did not come: what is left is its address.
        if (!data->hasText())
            break;
        [[fallthrough]];
    case outgoing::Take::Text:
        if (!dropped)
            return false;
        Q_EMIT written(data->text());
        return true;
    case outgoing::Take::Nothing:
        break;
    }
    // An empty clipboard is nothing to talk about.
    if (dropped)
        Q_EMIT toast(text("Could not open the file"));
    return false;
}

// It is written where the recordings are too: the daemon deletes what is in
// there with its message, and with its account.
void Outgoing::takePicture(const Held &batch, const QImage &picture)
{
    const QString folder = paths::outgoingDir(batch->to.first);
    static int number = 0;
    const QString path = QStringLiteral("%1/picture-%2-%3.png").arg(folder, QDateTime::currentDateTime().toString(QStringLiteral("yyyyMMdd-HHmmss-zzz"))).arg(++number);
    QThreadPool::globalInstance()->start([that = QPointer(this), batch, picture, folder, path] {
        // Quick to write, rather than small.
        const bool good = !folder.isEmpty() && picture.save(path, "PNG", 80) && QFile::setPermissions(path, QFile::ReadOwner | QFile::WriteOwner);
        QMetaObject::invokeMethod(qApp, [that, batch, path, good] {
            const auto item = good ? outgoing::itemOf(path) : std::nullopt;
            if (!item || !that) {
                QFile::remove(path);
                if (that)
                    Q_EMIT that->toast(text("Could not open the file"));
                return;
            }
            batch->items = {*item};
            batch->items.first().made = true;
            that->show(batch);
        });
    });
}

void Outgoing::removeAt(int row)
{
    if (!now_ || row < 0 || row >= now_->items.size())
        return;
    beginRemoveRows({}, row, row);
    discard(now_->items.takeAt(row));
    endRemoveRows();
    Q_EMIT changed();
}

void Outgoing::drop()
{
    if (!now_)
        return;
    beginResetModel();
    const Held batch = std::exchange(now_, {});
    endResetModel();
    for (const outgoing::Item &item : std::as_const(batch->items))
        discard(item);
    Q_EMIT changed();
    showWaiting();
}

// What came back while something else was looked at.
void Outgoing::showWaiting()
{
    if (!waiting_.isEmpty())
        QMetaObject::invokeMethod(this, [this] {
            if (!now_ && !waiting_.isEmpty())
                show(Held(waiting_.first()));
        }, Qt::QueuedConnection);
}

void Outgoing::send()
{
    if (!now_ || now_->items.isEmpty())
        return;
    now_->form.asVoice = asVoice();
    beginResetModel();
    const Held batch = std::exchange(now_, {});
    endResetModel();
    Q_EMIT changed();
    next(batch);
    showWaiting();
}

void Outgoing::next(const Held &batch)
{
    if (batch->items.isEmpty())
        return;
    // It may have another id since they were chosen.
    batch->to = chat_->calledNow(batch->to);
    const QVariantMap reply = chat_->replyNow(batch->to, std::exchange(batch->reply, {}));
    // The line over the entry says it no more.
    if (!reply.isEmpty() && chat_->key() == batch->to && chat_->reply()["id"] == reply["id"])
        chat_->takeReply(batch->to);
    QJsonObject request{{"account", batch->to.first}, {"chat", batch->to.second}};
    qsizetype count = 0;
    const QJsonValue replyId = reply.isEmpty() ? QJsonValue() : QJsonValue(reply["id"].toString());
    if (link_->has(QStringLiteral("send_files"))) {
        QJsonArray files;
        for (const auto &item : std::as_const(batch->items))
            files.append(QJsonObject{{"kind", item.kind}, {"path", item.path}, {"mime", item.mime}});
        request["method"] = QStringLiteral("send_files");
        request["selection"] = QJsonObject{
            {"local_id", batch->localId}, {"files", files}, {"caption", batch->words}, {"reply_to", replyId},
            {"as_files", batch->form.asFile}, {"as_voice", batch->form.asVoice}};
        count = files.size();
    } else {
        // Compatibility with an older service that takes one file at a time.
        const outgoing::Step step = outgoing::step(batch->items.first(), batch->words, batch->form);
        if (step.media.isEmpty()) {
            request["method"] = QStringLiteral("send_text");
            request["body"] = step.text;
            request["reply_to"] = replyId;
        } else {
            count = 1;
            QJsonObject media = step.media;
            media["reply_to"] = chat_->quotable(batch->to.first, reply);
            request["method"] = QStringLiteral("send_media");
            request["media"] = media;
        }
    }
    chat_->deliver(request, [this, batch, reply, count](const QString &error) {
        if (error.isEmpty()) {
            // The words went, by themselves or with the file.
            batch->words.clear();
            if (count)
                batch->items.remove(0, count);
            next(batch);
            return;
        }
        batch->reply = reply;
        chat_->replyAgain(batch->to, reply);
        waiting_.append(batch);
        if (!now_)
            show(batch);
        Q_EMIT toast(knownText(error).value_or(text("Could not send the file")));
    });
}

bool Outgoing::looks() const
{
    return now_ && std::any_of(now_->items.cbegin(), now_->items.cend(), [](const outgoing::Item &item) { return item.looks(); });
}

bool Outgoing::sounds() const
{
    return now_ && std::any_of(now_->items.cbegin(), now_->items.cend(), [](const outgoing::Item &item) { return item.kind == QLatin1String("audio"); });
}

bool Outgoing::voiceAllowed() const
{
    // Without a daemon that converts, only what is a voice message already can
    // leave as one.
    const bool converts = link_->has(QStringLiteral("voice_guard")) && !settings_->status()[QStringLiteral("voice_converter")].toString().isEmpty();
    return now_ && outgoing::canBeVoice(now_->items, converts);
}

void Outgoing::setAsFile(bool on)
{
    if (now_)
        now_->form.asFile = on;
    Q_EMIT changed();
}

void Outgoing::setAsVoice(bool on)
{
    if (now_)
        now_->form.asVoice = on;
    Q_EMIT changed();
}

void Outgoing::setWords(const QString &words)
{
    if (!now_ || now_->words == words)
        return;
    now_->words = words;
    Q_EMIT changed();
}

QVariant Outgoing::data(const QModelIndex &index, int role) const
{
    if (!checkIndex(index, CheckIndexOption::IndexIsValid))
        return {};
    const outgoing::Item &item = now_->items[index.row()];
    switch (role) {
    case PathRole:
        return item.path;
    case NameRole:
        // The name of one that was pasted says nothing.
        return item.made ? text("Photo") : QFileInfo(item.path).fileName();
    case SizeRole:
        return media::sizeText(item.size);
    case KindRole:
        return item.kind;
    case IconRole:
        return media::fileIcon(item.mime);
    }
    return {};
}

QHash<int, QByteArray> Outgoing::roleNames() const
{
    return {{PathRole, "path"}, {NameRole, "name"}, {SizeRole, "size"}, {KindRole, "kind"}, {IconRole, "icon"}};
}

Outgoing *DropSpot::outgoing_ = nullptr;

DropSpot::DropSpot(QQuickItem *parent)
    : QQuickItem(parent)
{
    setFlag(ItemAcceptsDrops);
    setAcceptedMouseButtons(Qt::NoButton);
}

void DropSpot::setOver(bool over)
{
    if (over_ == over)
        return;
    over_ = over;
    Q_EMIT overChanged();
}

void DropSpot::dragEnterEvent(QDragEnterEvent *event)
{
    // A text goes to the entry, wherever it is dropped, and is not sent: the
    // frame is not for it.
    const bool sent = event->mimeData()->hasUrls() || event->mimeData()->hasImage();
    takes_ = sent || event->mimeData()->hasText();
    event->setAccepted(takes_);
    if (takes_)
        event->setDropAction(Qt::CopyAction);
    setOver(sent);
}

void DropSpot::dragMoveEvent(QDragMoveEvent *event)
{
    event->setAccepted(takes_);
    if (takes_)
        event->setDropAction(Qt::CopyAction);
}

void DropSpot::dragLeaveEvent(QDragLeaveEvent *event)
{
    event->accept();
    setOver(false);
}

void DropSpot::dropEvent(QDropEvent *event)
{
    setOver(false);
    event->setDropAction(Qt::CopyAction);
    event->setAccepted(outgoing_ && outgoing_->takeAll(event->mimeData(), true));
}
