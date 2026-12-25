// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Fold.h"

#include "ChatLine.h"
#include "Messages.h"

namespace {

// Whether a character is only the accent of the one before it.
bool isAccent(QChar c)
{
    const char16_t u = c.unicode();
    return (u >= 0x300 && u <= 0x36f) || (u >= 0x1ab0 && u <= 0x1aff) || (u >= 0x1dc0 && u <= 0x1dff) || (u >= 0x20d0 && u <= 0x20ff)
        || (u >= 0xfe20 && u <= 0xfe2f);
}

} // namespace

QString search::fold(const QString &text)
{
    QString out = text.normalized(QString::NormalizationForm_KD).toLower();
    out.removeIf(isAccent);
    return out;
}

QString search::wanted(const QString &query)
{
    return fold(messages::oneLine(query));
}

search::Hit search::hit(const QJsonObject &chat, const QString &wanted)
{
    if (wanted.isEmpty())
        return Hit::None;
    if (fold(chat["name"].toString()).contains(wanted))
        return Hit::Named;
    return fold(Preview::of(chat).line()).contains(wanted) ? Hit::Said : Hit::None;
}
