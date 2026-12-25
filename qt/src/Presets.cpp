// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Presets.h"

#include "Shades.h"

#include <QCoreApplication>
#include <QRegularExpression>
#include <algorithm>
#include <array>

namespace {

// Accent, own bubble, others' bubble and background. Empty where there is none.
using Colors = std::array<QString, 4>;
constexpr const char *KEYS[] = {"accent", "bubble_mine", "bubble_theirs", "background"};

struct Preset {
    const char *name;
    // None in those that are no set of colours.
    const char *accent;
    // Own bubble, others' bubble and background.
    std::array<const char *, 3> light, dark;
};
constexpr Preset PRESETS[] = {
    {QT_TR_NOOP("System"), nullptr, {}, {}},
    {QT_TR_NOOP("Ocean"), "#1c71d8", {"#d0e3fa", "#ffffff", "#e8f0fa"}, {"#1a5fb4", "#263a52", "#101a26"}},
    {QT_TR_NOOP("Forest"), "#26a269", {"#cdeed9", "#ffffff", "#e9f4ed"}, {"#1f7a4f", "#24382d", "#0f1a14"}},
    {QT_TR_NOOP("Sunset"), "#e66100", {"#fde0c8", "#ffffff", "#fbf0e8"}, {"#c64600", "#4a3026", "#1f1410"}},
    {QT_TR_NOOP("Grape"), "#9141ac", {"#ecd9f3", "#ffffff", "#f5eef8"}, {"#813d9c", "#3d2b47", "#17101c"}},
    {QT_TR_NOOP("Rose"), "#e01b6a", {"#fbd0de", "#ffffff", "#fff5f8"}, {"#b5154f", "#43242f", "#1f1016"}},
    {QT_TR_NOOP("Sand"), "#986a44", {"#e8d5b5", "#ffffff", "#f3eadb"}, {"#6b4a2e", "#3a3026", "#1c1712"}},
    // Own bubbles have the whole accent, and the rest is the system's.
    {QT_TR_NOOP("Solid"), nullptr, {}, {}},
};
constexpr QLatin1String SYSTEM("System"), SOLID("Solid");
// What Rose was before it had two sets.
constexpr const char *OLD_ROSE[] = {"#e01b6a", "#b5154f", "#fbe3ec", "#fff5f8"};
// The accents the other interface may have had from its system.
constexpr const char *ACCENTS[] = {"#3584e4", "#2190a4", "#3a944a", "#c88800", "#ed5b00", "#e62d42", "#d56199", "#9141ac", "#6f8396"};

const Preset *find(const QString &name)
{
    const auto *const at = std::find_if(std::begin(PRESETS), std::end(PRESETS), [&](const Preset &one) { return name == QLatin1String(one.name); });
    return at == std::end(PRESETS) ? nullptr : at;
}

QColor parse(const QString &color)
{
    static const QRegularExpression form(QStringLiteral("^#[0-9a-fA-F]{6}$"));
    return form.match(color).hasMatch() ? QColor(color) : QColor();
}

Colors colorsOf(const QJsonObject &look)
{
    Colors out;
    for (size_t i = 0; i < out.size(); ++i)
        out[i] = look[QLatin1String(KEYS[i])].toString();
    return out;
}

void setColors(QJsonObject &look, const Colors &colors)
{
    for (size_t i = 0; i < colors.size(); ++i) {
        if (colors[i].isEmpty())
            look.remove(QLatin1String(KEYS[i]));
        else
            look[QLatin1String(KEYS[i])] = colors[i];
    }
}

Colors setOf(const Preset &preset, bool dark)
{
    const auto &set = dark ? preset.dark : preset.light;
    return {QLatin1String(preset.accent), QLatin1String(set[0]), QLatin1String(set[1]), QLatin1String(set[2])};
}

QString solid(const QColor &accent)
{
    return shades::solid(accent).name();
}

// Whether the colours are those of a theme.
bool isOf(const Colors &colors, const Preset &preset, const QColor &system)
{
    if (preset.accent)
        return colors == setOf(preset, false) || colors == setOf(preset, true);
    if (preset.name == SYSTEM)
        return colors == Colors();
    const auto &[accent, mine, theirs, background] = colors;
    if (mine.isEmpty() || !theirs.isEmpty() || !background.isEmpty())
        return false;
    if (const QColor own = parse(accent); own.isValid())
        return solid(own) == mine;
    // The system may have had another one of its own then.
    return solid(system) == mine || std::any_of(std::begin(ACCENTS), std::end(ACCENTS), [&](const char *one) { return solid(QColor(QLatin1String(one))) == mine; });
}

} // namespace

bool presets::isColor(const QString &key)
{
    return std::any_of(std::begin(KEYS), std::end(KEYS), [&](const char *one) { return key == QLatin1String(one); });
}

QStringList presets::names()
{
    QStringList out;
    for (const Preset &preset : PRESETS)
        out.append(QLatin1String(preset.name));
    return out;
}

QColor presets::accent(const QString &name)
{
    const Preset *preset = find(name);
    return preset && preset->accent ? QColor(QLatin1String(preset->accent)) : QColor();
}

bool presets::isSame(const QJsonObject &a, const QJsonObject &b)
{
    return a["preset"].toString() == b["preset"].toString() && colorsOf(a) == colorsOf(b);
}

QJsonObject presets::settled(QJsonObject look, const QColor &system)
{
    const Colors colors = colorsOf(look);
    if (const QString name = look.value(QLatin1String("preset")).toString(); !name.isEmpty()) {
        const Preset *preset = find(name);
        if (!preset || isOf(colors, *preset, system))
            return look;
    }
    look.remove(QStringLiteral("preset"));
    if (colors == Colors{QLatin1String(OLD_ROSE[0]), QLatin1String(OLD_ROSE[1]), QLatin1String(OLD_ROSE[2]), QLatin1String(OLD_ROSE[3])})
        look["preset"] = "Rose";
    for (const Preset &preset : PRESETS)
        if (preset.accent && isOf(colors, preset, system))
            look["preset"] = QLatin1String(preset.name);
    return look;
}

QJsonObject presets::worn(QJsonObject look, bool dark, const QColor &system)
{
    const Preset *preset = find(look.value(QLatin1String("preset")).toString());
    if (!preset)
        return look;
    Colors colors;
    if (preset->accent) {
        colors = setOf(*preset, dark);
    } else if (preset->name == SOLID) {
        colors[0] = look.value(QLatin1String("accent")).toString();
        const QColor own = parse(colors[0]);
        colors[1] = solid(own.isValid() ? own : system);
    }
    setColors(look, colors);
    return look;
}

QJsonObject presets::dressed(QJsonObject look, const QString &name, bool dark, const QColor &system)
{
    look.remove(QStringLiteral("wallpaper"));
    look.remove(QStringLiteral("accent"));
    look["preset"] = name;
    look = worn(look, dark, system);
    if (name == SYSTEM)
        look.remove(QStringLiteral("preset"));
    return look;
}

QJsonObject presets::recolored(const QJsonObject &look, bool dark, const QColor &system, const QString &key, const QJsonValue &color)
{
    const QJsonObject before = worn(look, dark, system);
    QJsonObject after = before;
    if (color.isNull())
        after.remove(key);
    else
        after[key] = color;
    // Except the one whose bubbles have the accent, whichever that is.
    if (look["preset"].toString() == SOLID && after.value(QLatin1String("accent")).toString() != before["accent"].toString())
        return worn(after, dark, system);
    after.remove(QStringLiteral("preset"));
    return after;
}
