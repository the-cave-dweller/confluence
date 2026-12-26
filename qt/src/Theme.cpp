// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Theme.h"

#include "Backdrop.h"
#include "Log.h"
#include "Paths.h"
#include "Presets.h"
#include "Senders.h"
#include "Shades.h"
#include "Texts.h"

#include <QEvent>
#include <QFile>
#include <QFontInfo>
#include <QGuiApplication>
#include <QJsonDocument>
#include <QPalette>
#include <QRegularExpression>
#include <QSaveFile>
#include <QSettings>
#include <QStyleHints>
#include <cmath>

using namespace shades;

namespace {

// How much of the accent is in what is behind the conversation, while that is the
// program's own, and of the text's colour in the line around a bubble.
constexpr qreal TINT = 0.05, EDGE_LIGHT = 0.1, EDGE_DARK = 0.06;
// How round a bubble is while nothing is chosen.
constexpr int RADIUS = 16;
// What there is between the edge of a bubble and a picture in it.
constexpr int INSIDE = 3;

// Of the names of people, on what is light and on what is dark. They are those
// of the GTK interface.
constexpr const char *SENDERS[2][senders::COLORS] = {
    {"#1a5fb4", "#1b7a4f", "#8f5400", "#a51d2d", "#813d9c", "#63452c", "#0f6e7c", "#b5154f"},
    {"#99c1f1", "#8ff0a4", "#f9d56e", "#f8a5a0", "#dc8add", "#d9b99b", "#7fd6e0", "#f7a0c0"},
};

QString file()
{
    return paths::configDir() + QStringLiteral("/appearance.json");
}

// Every field of the file, with what it says while nothing is chosen.
const QJsonObject &usual()
{
    static const QJsonObject all{{"scheme", "system"}, {"text_percent", 0}, {"motion", "system"}, {"network_mark", "badge"}, {"compact", false}, {"pattern", "dots"}, {"tails", "corner"},
        {"time_always", false}, {"preset", {}}, {"accent", {}}, {"bubble_mine", {}}, {"bubble_theirs", {}}, {"background", {}}, {"wallpaper", {}}, {"dim", 0}, {"radius", {}}, {"media_motion", {}}};
    return all;
}

// With every field, as the GTK interface writes them.
QJsonObject complete(QJsonObject look)
{
    for (auto it = usual().begin(); it != usual().end(); ++it)
        if (!look.contains(it.key()))
            look.insert(it.key(), it.value());
    return look;
}

// One of the colours that were chosen.
QColor colorIn(const QJsonObject &look, const char *key)
{
    static const QRegularExpression color(QStringLiteral("^#[0-9a-fA-F]{6}$"));
    const QString value = look.value(QLatin1String(key)).toString();
    return color.match(value).hasMatch() ? QColor(value) : QColor();
}

// Something that stands a little above what is behind it, whatever its colour.
QColor raised(const QColor &ground, bool dark)
{
    return dark ? mix(ground, Qt::white, 0.08) : lightness(ground) > 0.985 ? mix(ground, Qt::black, 0.05) : mix(ground, Qt::white, 0.75);
}

// The highlight of Plasma's colour scheme. The palette has it too when the
// platform theme of KDE is there, which is not always so.
QColor plasmaAccent()
{
    if (!qEnvironmentVariable("XDG_CURRENT_DESKTOP").split(QLatin1Char(':')).contains(QLatin1String("KDE")))
        return {};
    const QString home = qEnvironmentVariable("XDG_CONFIG_HOME", QDir::homePath() + QStringLiteral("/.config"));
    const QSettings globals(home + QStringLiteral("/kdeglobals"), QSettings::IniFormat);
    for (const char *key : {"Colors:Selection/BackgroundNormal", "AccentColor"}) {
        const QStringList parts = globals.value(QLatin1String(key)).toStringList();
        if (parts.size() >= 3)
            return QColor(parts[0].toInt(), parts[1].toInt(), parts[2].toInt());
    }
    return {};
}

} // namespace

Theme::Theme(QObject *parent)
    : QObject(parent)
{
    load();
    apply();
    connect(QGuiApplication::styleHints(), &QStyleHints::colorSchemeChanged, this, &Theme::apply);
    qApp->installEventFilter(this);
    // The other interface may be open too. A file replaced by another shows as
    // a change of its folder; one written in place, only as its own.
    QDir().mkpath(paths::configDir());
    watcher_.addPaths({paths::configDir(), file()});
    const auto reread = [this] {
        if (!watcher_.files().contains(file()))
            watcher_.addPath(file());
        if (load())
            apply();
    };
    connect(&watcher_, &QFileSystemWatcher::directoryChanged, this, reread);
    connect(&watcher_, &QFileSystemWatcher::fileChanged, this, reread);
}

bool Theme::eventFilter(QObject *object, QEvent *event)
{
    if (object == qApp && (event->type() == QEvent::ApplicationPaletteChange || event->type() == QEvent::ApplicationFontChange))
        QMetaObject::invokeMethod(this, &Theme::apply, Qt::QueuedConnection);
    return false;
}

bool Theme::load()
{
    QFile saved(file());
    if (!saved.open(QIODevice::ReadOnly))
        return false;
    const QJsonDocument document = QJsonDocument::fromJson(saved.readAll());
    if (!document.isObject())
        return false;
    const QJsonObject look = complete(document.object());
    if (look == look_)
        return false;
    // A theme whose name and colours nobody touched is still that one. Those of
    // one that goes with the accent of the system may be of an accent that this
    // had before.
    unsettled_ = !presets::isSame(look, look_);
    look_ = look;
    return true;
}

void Theme::save()
{
    // It is what will be read again, which is no change then.
    look_ = complete(look_);
    QDir().mkpath(paths::configDir());
    QSaveFile saved(file());
    if (!saved.open(QIODevice::WriteOnly) || saved.write(QJsonDocument(look_).toJson()) < 0 || !saved.commit())
        qCWarning(LOG) << "[theme] saving the appearance:" << saved.errorString();
}

QColor Theme::systemAccent()
{
    const QColor plasma = plasmaAccent();
    return plasma.isValid() ? plasma : QGuiApplication::palette().color(QPalette::Active, QPalette::Highlight);
}

Theme::Grounds Theme::groundsOf(const QJsonObject &look, const QColor &accent) const
{
    Grounds on;
    on.background = colorIn(look, "background");
    // Over a picture nothing is known of what is behind, and what stands on it
    // has the colours of the window.
    const bool pictured = !wallpaperOf(look).isEmpty();
    const bool own = on.background.isValid() && !pictured;
    on.onBackground = own ? textOn(on.background) : text_;
    // While the background is the program's own it has some of the accent, and
    // the pattern over that.
    if (!on.background.isValid())
        on.background = patterned(look) ? mix(window_, accent, TINT) : window_;
    const QColor ground = pictured ? window_ : on.background;
    const QColor card = own ? cardOn(ground) : raised(ground, dark_);
    on.plate = pictured ? window_ : card;
    on.onPlate = own ? textOn(on.plate) : text_;
    // The bubbles that were not chosen go with the background, not with the
    // theme's own.
    on.mine = colorIn(look, "bubble_mine");
    on.onMine = on.mine.isValid() ? textOn(on.mine) : on.onBackground;
    if (!on.mine.isValid())
        on.mine = mix(ground, accent, 0.24);
    on.theirs = colorIn(look, "bubble_theirs");
    on.onTheirs = on.theirs.isValid() ? textOn(on.theirs) : own ? on.onPlate : text_;
    if (!on.theirs.isValid())
        on.theirs = card;
    return on;
}

void Theme::apply()
{
    if (std::exchange(applying_, true))
        return;
    // The desktop is asked for the scheme, so its dialogs follow; where it
    // cannot give it, the colours below stand in.
    const QString scheme = look_["scheme"].toString();
    QStyleHints *hints = QGuiApplication::styleHints();
    hints->setColorScheme(scheme == QLatin1String("dark") ? Qt::ColorScheme::Dark : scheme == QLatin1String("light") ? Qt::ColorScheme::Light : Qt::ColorScheme::Unknown);
    const QPalette palette = QGuiApplication::palette();
    const bool paletteDark = lightness(palette.color(QPalette::Window)) < 0.5;
    if (scheme == QLatin1String("dark") || scheme == QLatin1String("light"))
        dark_ = scheme == QLatin1String("dark");
    else
        dark_ = hints->colorScheme() == Qt::ColorScheme::Unknown ? paletteDark : hints->colorScheme() == Qt::ColorScheme::Dark;

    if (dark_ == paletteDark) {
        window_ = palette.color(QPalette::Window);
        text_ = palette.color(QPalette::WindowText);
    } else {
        window_ = dark_ ? QColor(0x24, 0x24, 0x28) : QColor(0xf5, 0xf5, 0xf7);
        text_ = dark_ ? QColor(0xf2, 0xf2, 0xf2) : QColor(0x1e, 0x1e, 0x22);
    }
    card_ = raised(window_, dark_);
    dim_ = withAlpha(text_, 0.65);
    line_ = withAlpha(text_, 0.13);
    hover_ = withAlpha(text_, 0.06);
    press_ = withAlpha(text_, 0.13);

    const QColor system = systemAccent();
    // Here and not where it is read, for another accent may come with the scheme.
    if (std::exchange(unsettled_, false))
        look_ = complete(presets::settled(look_, system));
    worn_ = presets::worn(look_, dark_, system);
    accent_ = colorIn(worn_, "accent");
    if (!accent_.isValid())
        accent_ = system;
    onAccent_ = textOn(accent_);
    accentText_ = dark_ ? mix(accent_, Qt::white, 0.45) : mix(accent_, Qt::black, 0.2);

    const Grounds on = groundsOf(worn_, accent_);
    background_ = on.background;
    onBackground_ = on.onBackground;
    plate_ = on.plate;
    onPlate_ = on.onPlate;
    mine_ = on.mine;
    onMine_ = on.onMine;
    theirs_ = on.theirs;
    onTheirs_ = on.onTheirs;
    theirsEdge_ = isDark(theirs_) ? mix(theirs_, Qt::white, EDGE_DARK) : mix(theirs_, Qt::black, EDGE_LIGHT);
    mineDim_ = faint(onMine_, mine_);
    theirsDim_ = faint(onTheirs_, theirs_);
    plateDim_ = faint(onPlate_, plate_);
    const Ticks inside = ticks(accent_, mine_), outside = ticks(accent_, plate_);
    mineArrived_ = inside.arrived;
    mineRead_ = inside.read;
    plateArrived_ = outside.arrived;
    plateRead_ = outside.read;
    mineAccent_ = readable(accent_, mine_);
    theirsAccent_ = readable(accent_, theirs_);
    backgroundAccent_ = readable(accent_, background_);
    error_ = dark_ ? QColor(0xff, 0x7b, 0x72) : QColor(0xc0, 0x1c, 0x28);
    success_ = QColor(0x26, 0xa2, 0x69);
    warning_ = dark_ ? QColor(0xf8, 0xe4, 0x5c) : QColor(0x90, 0x55, 0x00);

    fontSize_ = std::max(14, QFontInfo(QGuiApplication::font()).pixelSize());
    small_ = std::max(12, int(std::lround(fontSize_ * 0.85)));
    applying_ = false;
    Q_EMIT changed();
}

QColor Theme::readable(const QColor &color, const QColor &on)
{
    return shades::readable(color, on);
}

QColor Theme::senderColor(int which, const QColor &ground, bool quoted)
{
    const bool light = lightness(ground) > 0.6;
    const QColor color = QColor::fromString(QLatin1String(SENDERS[light ? 0 : 1][std::clamp(which, 0, senders::COLORS - 1)]));
    const QColor name = readable(color, ground);
    if (!quoted)
        return name;
    // The tint takes the ground of a quote nearer to its text. Where that would
    // turn the name to the other side, it stays.
    const QColor there = readable(color, mix(ground, light ? Qt::black : Qt::white, quoteTint()));
    return contrast(there, ground) >= 4.5 ? there : name;
}

int Theme::wallpaperDim() const
{
    const double percent = look_["dim"].toDouble();
    return percent > 0 && percent == std::floor(percent) ? int(std::min<double>(percent, MOST_DIM)) : 0;
}

qreal Theme::messageScale() const
{
    const int percent = look_["text_percent"].toInt();
    return percent > 0 ? std::clamp(percent, 70, 200) / 100.0 : 1.0;
}

int Theme::radius() const
{
    return look_["radius"].isDouble() ? std::clamp(look_["radius"].toInt(), 0, 28) : RADIUS;
}

QList<int> Theme::corners(int radius, bool drawn, bool begins, bool ends, bool mine)
{
    const int joined = std::min(radius, 6), tail = drawn ? 0 : std::min(radius, 2);
    const int above = begins ? radius : joined, below = ends ? tail : joined;
    return mine ? QList<int>{radius, above, radius, below} : QList<int>{above, radius, below, radius};
}

QList<int> Theme::within(const QList<int> &corners, int which)
{
    QList<int> out;
    for (qsizetype i = 0; i < corners.size(); ++i)
        out.append(which & (1 << i) ? std::max(0, corners[i] - INSIDE) : 0);
    return out;
}

QString Theme::pattern() const
{
    return backdrop::named(look_["pattern"].toString());
}

bool Theme::patterned(const QJsonObject &look)
{
    return backdrop::named(look["pattern"].toString()) != QLatin1String("none") && wallpaperOf(look).isEmpty();
}

QString Theme::tile() const
{
    return patterned(look_) ? backdrop::address(pattern(), isDark(background_)) : QString();
}

int Theme::tileSide() const
{
    return backdrop::side(pattern());
}

QVariantMap Theme::look() const
{
    QVariantMap out;
    for (auto it = worn_.begin(); it != worn_.end(); ++it)
        if (!it.value().isNull())
            out.insert(it.key(), it.value().toVariant());
    return out;
}

QVariantList Theme::presets() const
{
    QVariantList out;
    const QColor system = systemAccent();
    for (const QString &name : presets::names()) {
        // Nothing else that was chosen is in it.
        const QJsonObject look = presets::dressed(usual(), name, dark_, system);
        const QColor accent = colorIn(look, "accent");
        const Grounds on = groundsOf(look, accent.isValid() ? accent : system);
        out.append(QVariantMap{{"name", name}, {"title", ::text(name)}, {"background", on.background}, {"theirs", on.theirs}, {"mine", on.mine}});
    }
    return out;
}

QString Theme::worn() const
{
    if (const QString name = look_["preset"].toString(); !name.isEmpty())
        return name;
    // Those of the system are no theme, and have no name in the file.
    return presets::isSame(look_, {}) ? presets::names().first() : QString();
}

void Theme::set(const QString &key, const QVariant &value)
{
    if (presets::isColor(key)) {
        look_ = presets::recolored(look_, dark_, systemAccent(), key, value.isNull() ? QJsonValue() : QJsonValue(value.toString()));
    } else if (value.isNull()) {
        look_.remove(key);
    } else if (key == QLatin1String("text_percent")) {
        // A hundred is the default, kept as zero.
        look_[key] = value.toInt() == 100 ? 0 : value.toInt();
    } else if (key == QLatin1String("radius")) {
        if (value.toInt() == RADIUS)
            look_.remove(key);
        else
            look_[key] = value.toInt();
    } else if (key == QLatin1String("dim")) {
        look_[key] = std::clamp(value.toInt(), 0, MOST_DIM);
    } else if (key == QLatin1String("compact") || key == QLatin1String("time_always")) {
        look_[key] = value.toBool();
    } else {
        look_[key] = value.toString();
    }
    save();
    apply();
}

void Theme::applyPreset(const QString &name)
{
    if (!presets::names().contains(name))
        return;
    look_ = presets::dressed(look_, name, dark_, systemAccent());
    save();
    apply();
}

void Theme::restore()
{
    for (auto it = usual().begin(); it != usual().end(); ++it)
        look_.remove(it.key());
    save();
    apply();
}
