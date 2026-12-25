// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Links.h"

#include <QStringView>
#include <algorithm>
#include <utility>

namespace {

constexpr QLatin1String SCHEMES[]{QLatin1String("https://"), QLatin1String("http://")};
// What closes something that was opened before it.
constexpr std::pair<char16_t, char16_t> PAIRS[]{{u'(', u')'}, {u'[', u']'}, {u'{', u'}'}};

// Whether a link ends before this character. The marks that turn the direction
// of a text are none of its own: they could show another address than the one
// that opens.
bool ends(QChar c)
{
    static constexpr QStringView CLOSE = u"<>\"`«»“”„，。、；：！？（）「」『』【】《》";
    const char16_t code = c.unicode();
    return c.isSpace() || c.category() == QChar::Other_Control || CLOSE.contains(c) || (code >= 0x200b && code <= 0x200f) || (code >= 0x202a && code <= 0x202e)
        || (code >= 0x2060 && code <= 0x2069) || code == 0xfeff;
}

// Takes off what belongs to the sentence around a link: the full stop after it,
// or a bracket that was opened before it.
QStringView bare(QStringView link)
{
    while (!link.isEmpty()) {
        const QChar last = link.back();
        const auto pair = std::find_if(std::begin(PAIRS), std::end(PAIRS), [last](const auto &one) { return one.second == last.unicode(); });
        const bool ofTheSentence = pair == std::end(PAIRS) ? QStringView(u".,;:!?'’…").contains(last) : link.count(QChar(pair->second)) > link.count(QChar(pair->first));
        if (!ofTheSentence)
            break;
        link.chop(1);
    }
    return link;
}

// The link that begins where `text` does, if one does.
QStringView atStart(QStringView text)
{
    const auto scheme = std::find_if(std::begin(SCHEMES), std::end(SCHEMES), [text](QLatin1String one) { return text.startsWith(one, Qt::CaseInsensitive); });
    if (scheme == std::end(SCHEMES))
        return {};
    const QStringView link = bare(text.first(std::find_if(text.begin(), text.end(), ends) - text.begin()));
    const QStringView address = link.sliced(std::min(link.size(), scheme->size()));
    if (address.isEmpty())
        return {};
    const char32_t first = address.size() > 1 && address[0].isHighSurrogate() ? QChar::surrogateToUcs4(address[0], address[1]) : address[0].unicode();
    return QChar::isLetterOrNumber(first) || first == U'[' ? link : QStringView();
}

} // namespace

QList<links::Range> links::find(const QString &text)
{
    QList<Range> found;
    const QStringView all(text);
    for (qsizetype at = 0; at < all.size(); ++at) {
        // Not in the middle of a word, nor of the link before.
        if (at > 0 && all[at - 1].unicode() < 128 && all[at - 1].isLetterOrNumber())
            continue;
        const QStringView link = atStart(all.sliced(at));
        if (link.isEmpty())
            continue;
        found.append({at, link.size()});
        at += link.size() - 1;
    }
    return found;
}

QStringList links::of(const QString &text)
{
    QStringList out;
    const QList<Range> found = find(text);
    for (const Range &one : found)
        if (const QString link = text.sliced(one.at, one.length); !out.contains(link))
            out.append(link);
    return out;
}
