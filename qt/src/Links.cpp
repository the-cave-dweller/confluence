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

// A tap on the same link within this time belongs to the one before.
constexpr qint64 AGAIN_MS = 700;

// The spaces that keep what is beside them in one line, as in a large number.
constexpr QStringView FIXED = u"\u00a0\u2007\u202f";

// How many common spaces take about as much room as this one.
int spacesIn(char16_t space)
{
    switch (space) {
    case 0x2001:
    case 0x2003:
    case 0x3000:
        return 4;
    case 0x2000:
    case 0x2002:
        return 2;
    default:
        return 1;
    }
}

// A piece of a text that is no markup. What this kind of markup takes for one
// space, or for none, is written out; a line may go on in another one at the
// last of several.
QString escaped(QStringView text, qsizetype from, qsizetype to)
{
    const auto isBreak = [](char16_t c) { return c == u'\r' || c == u'\n' || c == 0x2028 || c == 0x2029; };
    QString out;
    out.reserve(to - from);
    for (qsizetype i = from; i < to; ++i) {
        const char16_t c = text[i].unicode();
        if (c == u'<')
            out += QLatin1String("&lt;");
        else if (c == u'>')
            out += QLatin1String("&gt;");
        else if (c == u'&')
            out += QLatin1String("&amp;");
        else if (c == u'"')
            out += QLatin1String("&quot;");
        else if (c == u'\r' && i + 1 < text.size() && text[i + 1] == u'\n')
            continue;
        else if (isBreak(c))
            out += QLatin1String("<br>");
        else if (c == u'\t')
            out += QLatin1String("&nbsp;&nbsp;&nbsp;&nbsp;");
        else if (text[i].isSpace()) {
            const int before = spacesIn(c) - 1;
            for (int n = 0; n < before; ++n)
                out += QLatin1String("&nbsp;");
            const bool begins = before == 0 && (i == 0 || isBreak(text[i - 1].unicode()));
            out += !FIXED.contains(text[i]) && !begins && i + 1 < text.size() && !text[i + 1].isSpace() ? QLatin1String(" ") : QLatin1String("&nbsp;");
        } else
            out += text[i];
    }
    return out;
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

QString links::markup(const QString &text)
{
    QString out;
    qsizetype from = 0;
    const QList<Range> found = find(text);
    for (const Range &one : found) {
        // The address is taken as it is, and has nothing that could end it.
        out += escaped(text, from, one.at) + QStringLiteral("<a href=\"%1\">%2</a>").arg(text.sliced(one.at, one.length), escaped(text, one.at, one.at + one.length));
        from = one.at + one.length;
    }
    return found.isEmpty() ? QString() : out + escaped(text, from, text.size());
}

bool links::Last::opens(const QString &link, qint64 now)
{
    if (link == link_ && now - at_ < AGAIN_MS)
        return false;
    link_ = link;
    at_ = now;
    return true;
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
