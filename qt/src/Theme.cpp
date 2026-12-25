// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Theme.h"

#include "Log.h"
#include "Paths.h"
#include "Senders.h"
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
#include <array>
#include <cmath>

namespace {

struct Preset {
    const char *name;
    // Accent, own bubble, others' bubble, background; empty clears them.
    std::array<const char *, 4> colors;
};
constexpr Preset PRESETS[] = {
    {QT_TR_NOOP("System"), {}},
    {QT_TR_NOOP("Ocean"), {"#1c71d8", "#1a5fb4", "#263a52", "#101a26"}},
    {QT_TR_NOOP("Forest"), {"#26a269", "#1f7a4f", "#24382d", "#0f1a14"}},
    {QT_TR_NOOP("Sunset"), {"#e66100", "#c64600", "#4a3026", "#1f1410"}},
    {QT_TR_NOOP("Grape"), {"#9141ac", "#813d9c", "#3d2b47", "#17101c"}},
    {QT_TR_NOOP("Rose"), {"#e01b6a", "#b5154f", "#fbe3ec", "#fff5f8"}},
    {QT_TR_NOOP("Sand"), {"#986a44", "#e8d5b5", "#ffffff", "#f3eadb"}},
};
constexpr const char *COLOR_KEYS[] = {"accent", "bubble_mine", "bubble_theirs", "background"};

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

QColor mix(const QColor &a, const QColor &b, qreal share)
{
    const auto blend = [share](int x, int y) { return int(std::lround(x * (1 - share) + y * share)); };
    return QColor(blend(a.red(), b.red()), blend(a.green(), b.green()), blend(a.blue(), b.blue()));
}

// Perceived lightness, 0 to 1.
qreal lightness(const QColor &c)
{
    return (0.299 * c.red() + 0.587 * c.green() + 0.114 * c.blue()) / 255;
}

QColor textOn(const QColor &c)
{
    return lightness(c) > 0.6 ? QColor(0, 0, 0, 222) : QColor(Qt::white);
}

// A card on a background of the user's own: a shade of it that stands out.
QColor cardOn(const QColor &ground)
{
    return mix(ground, Qt::white, lightness(ground) > 0.6 ? 0.6 : 0.1);
}

QColor withAlpha(QColor c, qreal alpha)
{
    c.setAlphaF(float(alpha));
    return c;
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
        const QJsonObject before = look_;
        load();
        if (look_ != before)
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

void Theme::load()
{
    QFile saved(file());
    if (!saved.open(QIODevice::ReadOnly))
        return;
    const QJsonDocument document = QJsonDocument::fromJson(saved.readAll());
    if (document.isObject())
        look_ = document.object();
}

void Theme::save()
{
    // Every field, as the GTK interface writes them.
    QJsonObject out = look_;
    if (!out.contains(QLatin1String("scheme")))
        out["scheme"] = "system";
    if (!out.contains(QLatin1String("text_percent")))
        out["text_percent"] = 0;
    if (!out.contains(QLatin1String("motion")))
        out["motion"] = "system";
    if (!out.contains(QLatin1String("network_mark")))
        out["network_mark"] = "badge";
    if (!out.contains(QLatin1String("compact")))
        out["compact"] = false;
    for (const char *key : {"accent", "bubble_mine", "bubble_theirs", "background", "wallpaper", "radius", "media_motion"})
        if (!out.contains(QLatin1String(key)))
            out[QLatin1String(key)] = QJsonValue::Null;
    QDir().mkpath(paths::configDir());
    QSaveFile saved(file());
    if (!saved.open(QIODevice::WriteOnly) || saved.write(QJsonDocument(out).toJson()) < 0 || !saved.commit())
        qCWarning(LOG) << "[theme] saving the appearance:" << saved.errorString();
}

void Theme::apply()
{
    if (std::exchange(applying_, true))
        return;
    const auto chosen = [this](const char *key) {
        static const QRegularExpression color(QStringLiteral("^#[0-9a-fA-F]{6}$"));
        const QString value = look_[QLatin1String(key)].toString();
        return color.match(value).hasMatch() ? QColor(value) : QColor();
    };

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
    // Cards stand a little above the window, whatever its colour.
    card_ = dark_ ? mix(window_, Qt::white, 0.08) : lightness(window_) > 0.985 ? mix(window_, Qt::black, 0.05) : mix(window_, Qt::white, 0.75);
    dim_ = withAlpha(text_, 0.65);
    line_ = withAlpha(text_, 0.13);
    hover_ = withAlpha(text_, 0.06);
    press_ = withAlpha(text_, 0.13);

    accent_ = chosen("accent");
    if (!accent_.isValid())
        accent_ = plasmaAccent();
    if (!accent_.isValid())
        accent_ = palette.color(QPalette::Active, QPalette::Highlight);
    onAccent_ = textOn(accent_);
    accentText_ = dark_ ? mix(accent_, Qt::white, 0.45) : mix(accent_, Qt::black, 0.2);

    background_ = chosen("background");
    // Over a picture nothing is known of what is behind, and what stands on it
    // has the colours of the window.
    const bool tinted = background_.isValid() && wallpaper().isEmpty();
    onBackground_ = tinted ? textOn(background_) : text_;
    if (!background_.isValid())
        background_ = window_;
    plate_ = tinted ? cardOn(background_) : wallpaper().isEmpty() ? card_ : window_;
    onPlate_ = tinted ? textOn(plate_) : text_;
    // The bubbles that were not chosen go with the background, not with the
    // theme's own.
    mine_ = chosen("bubble_mine");
    onMine_ = mine_.isValid() ? textOn(mine_) : onBackground_;
    if (!mine_.isValid())
        mine_ = mix(tinted ? background_ : window_, accent_, 0.24);
    theirs_ = chosen("bubble_theirs");
    onTheirs_ = theirs_.isValid() ? textOn(theirs_) : tinted ? onPlate_ : text_;
    if (!theirs_.isValid())
        theirs_ = tinted ? plate_ : card_;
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

qreal Theme::contrast(const QColor &a, const QColor &b)
{
    const auto luminance = [](const QColor &c) {
        const auto linear = [](qreal v) { return v <= 0.04045 ? v / 12.92 : std::pow((v + 0.055) / 1.055, 2.4); };
        return 0.2126 * linear(c.redF()) + 0.7152 * linear(c.greenF()) + 0.0722 * linear(c.blueF());
    };
    const qreal x = luminance(a), y = luminance(b);
    return (std::max(x, y) + 0.05) / (std::min(x, y) + 0.05);
}

QColor Theme::readable(const QColor &color, const QColor &on)
{
    // On some grounds of a middling lightness not even white reads.
    std::array<QColor, 2> ends{Qt::white, Qt::black};
    if (lightness(on) > 0.6)
        std::swap(ends[0], ends[1]);
    for (const QColor &end : ends)
        for (int step = 0; step <= 10; ++step)
            if (const QColor mixed = mix(color, end, step / 10.0); contrast(mixed, on) >= 4.5)
                return mixed;
    return ends[0];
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

qreal Theme::messageScale() const
{
    const int percent = look_["text_percent"].toInt();
    return percent > 0 ? std::clamp(percent, 70, 200) / 100.0 : 1.0;
}

int Theme::radius() const
{
    return look_["radius"].isDouble() ? std::clamp(look_["radius"].toInt(), 0, 28) : 16;
}

QVariantMap Theme::look() const
{
    QVariantMap out;
    for (auto it = look_.begin(); it != look_.end(); ++it)
        if (!it.value().isNull())
            out.insert(it.key(), it.value().toVariant());
    return out;
}

QVariantList Theme::presets() const
{
    QVariantList out;
    for (const Preset &preset : PRESETS) {
        const QString name = QString::fromLatin1(preset.name);
        out.append(QVariantMap{{"name", name}, {"title", ::text(name)}, {"accent", QString::fromLatin1(preset.colors[0])}});
    }
    return out;
}

void Theme::set(const QString &key, const QVariant &value)
{
    if (value.isNull()) {
        look_.remove(key);
    } else if (key == QLatin1String("text_percent")) {
        // A hundred is the default, kept as zero.
        look_[key] = value.toInt() == 100 ? 0 : value.toInt();
    } else if (key == QLatin1String("radius")) {
        if (value.toInt() == 16)
            look_.remove(key);
        else
            look_[key] = value.toInt();
    } else if (key == QLatin1String("compact")) {
        look_[key] = value.toBool();
    } else {
        look_[key] = value.toString();
    }
    save();
    apply();
}

void Theme::applyPreset(const QString &name)
{
    for (const Preset &preset : PRESETS) {
        if (name != QLatin1String(preset.name))
            continue;
        for (int i = 0; i < 4; ++i) {
            if (preset.colors[i])
                look_[QLatin1String(COLOR_KEYS[i])] = QString::fromLatin1(preset.colors[i]);
            else
                look_.remove(QLatin1String(COLOR_KEYS[i]));
        }
        look_.remove(QStringLiteral("wallpaper"));
    }
    save();
    apply();
}
