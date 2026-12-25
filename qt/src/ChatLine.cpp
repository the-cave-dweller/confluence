// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "ChatLine.h"

#include "Rights.h"
#include "Texts.h"

namespace {

// What the daemon puts in front of a message that is no text: the sign, the
// icon that is shown for it, and the word when nothing else is said.
struct Sign {
    const char *sign, *icon, *word;
};
constexpr Sign SIGNS[]{
    {"📷", "pictures", QT_TR_NOOP("Photo")},
    {"🎬", "film", QT_TR_NOOP("Video")},
    {"🎵", "music", QT_TR_NOOP("Audio")},
    {"🎤", "mic", QT_TR_NOOP("Voice message")},
    {"🏷", "confluence-sticker-symbolic", QT_TR_NOOP("Sticker")},
    {"📎", "attach", QT_TR_NOOP("File")},
};
// The same for calls, which say nothing else.
constexpr Sign CALLS[]{{"📹", "camera", QT_TR_NOOP("Video call")}, {"📞", "phone", QT_TR_NOOP("Voice call")}};

} // namespace

Preview Preview::of(const QJsonObject &chat)
{
    Preview out;
    QString said = chat["preview"].toString();
    if (!rights::isDirect(chat) && !chat["last_outgoing"].toBool())
        if (const qsizetype end = said.indexOf(QLatin1String(": ")); end > 0 && !said.first(end).trimmed().isEmpty()) {
            out.sender = said.first(end);
            said = said.sliced(end + 2);
        }
    if (said == QString::fromUtf8("🚫")) {
        out.text = ::text("Message deleted");
        out.deleted = true;
        return out;
    }
    for (const Sign &call : CALLS)
        if (said == QString::fromUtf8(call.sign)) {
            out.icon = QString::fromLatin1(call.icon);
            out.text = ::text(call.word);
            out.call = true;
            return out;
        }
    for (const Sign &one : SIGNS) {
        const QString sign = QString::fromUtf8(one.sign);
        if (!said.startsWith(sign))
            continue;
        // Somebody may begin a text with one of them, and does not always go
        // on with a space.
        const QString rest = said.sliced(sign.size());
        if (!rest.isEmpty() && !rest.startsWith(QLatin1Char(' ')))
            continue;
        out.icon = QString::fromLatin1(one.icon);
        out.text = rest.trimmed().isEmpty() ? ::text(one.word) : rest.trimmed();
        return out;
    }
    out.text = said;
    return out;
}

QString chatline::delivery(const QJsonObject &chat, const Preview &preview)
{
    if (!chat["last_outgoing"].toBool() || preview.call || preview.text.isEmpty())
        return {};
    return chat["last_status"].toString(QStringLiteral("sent"));
}

chatline::Measure chatline::measure(bool narrow, bool compact)
{
    if (compact)
        return {36, 56};
    return narrow ? Measure{52, 72} : Measure{44, 64};
}

QString chatline::countText(int count)
{
    return count > 99 ? QStringLiteral("99+") : QString::number(count);
}
