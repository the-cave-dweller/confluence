// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Theme.h"

#include "Album.h"
#include "Paths.h"
#include "Presets.h"
#include "Senders.h"
#include "Shades.h"
#include "Tests.h"

#include <QFile>
#include <QFileSystemWatcher>
#include <QGuiApplication>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QPalette>
#include <QSaveFile>
#include <QSignalSpy>
#include <cmath>

// The look the user chose, and what follows from it. Many of the cases are those of
// the GTK interface, by the same names.
class ThemeTest : public QObject
{
    Q_OBJECT
    std::unique_ptr<Theme> theme_;

    // The accents a system may have.
    static constexpr const char *ACCENTS[] = {"#3584e4", "#2190a4", "#3a944a", "#c88800", "#ed5b00", "#e62d42", "#d56199", "#9141ac", "#6f8396"};

    QColor color(const char *name) const { return theme_->property(name).value<QColor>(); }
    // The four colours of a look, as they are kept; empty where there is none.
    static QStringList colors(const QJsonObject &look)
    {
        QStringList out;
        for (const char *key : {"accent", "bubble_mine", "bubble_theirs", "background"})
            out.append(look[QLatin1String(key)].toString());
        return out;
    }
    static QString preset(const QJsonObject &look) { return look["preset"].toString(); }
    static QJsonObject kept()
    {
        QFile file(paths::configDir() + "/appearance.json");
        return file.open(QIODevice::ReadOnly) ? QJsonDocument::fromJson(file.readAll()).object() : QJsonObject();
    }
    // Starts with a file as another version or a hand wrote it.
    void start(const QByteArray &written)
    {
        theme_.reset();
        QFile file(paths::configDir() + "/appearance.json");
        QVERIFY(file.open(QIODevice::WriteOnly));
        file.write(written);
        file.close();
        theme_ = std::make_unique<Theme>();
    }
    // Writes a file into the folder of the look, and waits until whoever
    // watches that has heard of it.
    static void write(const QString &name, const QByteArray &text)
    {
        QFileSystemWatcher watcher({paths::configDir()});
        QSignalSpy heard(&watcher, &QFileSystemWatcher::directoryChanged);
        QSaveFile file(paths::configDir() + '/' + name);
        QVERIFY(file.open(QIODevice::WriteOnly) && file.write(text) == text.size() && file.commit());
        QVERIFY(heard.wait());
        QTest::qWait(50);
    }
    // The accent of the system is another one.
    void change(const QColor &accent)
    {
        QPalette palette = QGuiApplication::palette();
        palette.setColor(QPalette::Highlight, accent);
        QGuiApplication::setPalette(palette);
        QTRY_COMPARE(color("accent"), accent);
    }
    // Whether an accent and a ground of its own tell what was read from what
    // only arrived.
    static void apart(const QColor &accent, const QColor &on, qreal least, const QByteArray &where)
    {
        const shades::Ticks ticks = shades::ticks(accent, on);
        const QByteArray what = where + ": " + ticks.read.name().toUtf8() + " and " + ticks.arrived.name().toUtf8() + " on " + on.name().toUtf8();
        QVERIFY2(shades::contrast(ticks.read, ticks.arrived) >= least, what.constData());
        // One is seen as well as the other, as far as anything is there.
        const QColor all = shades::mix(on, shades::isDark(on) ? Qt::white : Qt::black, shades::isDark(on) ? 1 : 0.87);
        QVERIFY2(ticks.arrived == all || shades::contrast(ticks.arrived, on) >= 3, what.constData());
        QVERIFY2(shades::contrast(ticks.read, on) >= 4.5, what.constData());
    }
    // Six steps of each of the three.
    static QList<QColor> many()
    {
        QList<QColor> all;
        for (int i = 0; i < 216; ++i)
            all.append(QColor(i / 36 * 0x33, i / 6 % 6 * 0x33, i % 6 * 0x33));
        return all;
    }
    // Of one colour on another, as the guidelines for readable text measure it.
    static qreal contrast(const QColor &text, const QColor &on)
    {
        const auto over = [&](float a, float b) { return a * text.alphaF() + b * (1 - text.alphaF()); };
        const auto light = [](qreal r, qreal g, qreal b) {
            const auto part = [](qreal v) { return v <= 0.04045 ? v / 12.92 : std::pow((v + 0.055) / 1.055, 2.4); };
            return 0.2126 * part(r) + 0.7152 * part(g) + 0.0722 * part(b);
        };
        const qreal a = light(over(text.redF(), on.redF()), over(text.greenF(), on.greenF()), over(text.blueF(), on.blueF()));
        const qreal b = light(on.redF(), on.greenF(), on.blueF());
        return (std::max(a, b) + 0.05) / (std::min(a, b) + 0.05);
    }

private Q_SLOTS:
    void init()
    {
        QDir(paths::configDir()).removeRecursively();
        theme_ = std::make_unique<Theme>();
    }
    void cleanup()
    {
        theme_.reset();
        QGuiApplication::setPalette(QPalette());
    }

    void aBackgroundOfTheUsersOwnBringsItsTextAndItsBubbles()
    {
        // A light one under a dark interface.
        theme_->set("scheme", "dark");
        const QColor card = color("card");
        theme_->set("background", "#fff5f8");
        QCOMPARE(color("theirs").name(), "#fffbfc");
        QCOMPARE(color("onTheirs"), QColor(0, 0, 0, 222));
        QCOMPARE(color("onBackground"), QColor(0, 0, 0, 222));
        QCOMPARE(color("plate").name(), "#fffbfc");
        // A dark one under a light interface.
        theme_->set("scheme", "light");
        theme_->set("background", "#101a26");
        QCOMPARE(color("theirs").name(), "#28313c");
        QCOMPARE(color("onTheirs"), QColor(Qt::white));
        QCOMPARE(color("onBackground"), QColor(Qt::white));
        // The colours the user gave the bubbles win.
        theme_->set("bubble_theirs", "#f0f0f0");
        QCOMPARE(color("theirs").name(), "#f0f0f0");
        QCOMPARE(color("onTheirs"), QColor(0, 0, 0, 222));
        // The rest of the program keeps its own.
        theme_->set("scheme", "dark");
        QCOMPARE(color("card"), card);
        theme_->applyPreset("System");
        theme_->set("pattern", "none");
        QCOMPARE(color("theirs"), card);
        QCOMPARE(color("onTheirs"), color("text"));
    }

    void aReadyMadeThemeFollowsLightAndDark()
    {
        const QJsonObject before{{"radius", 8}, {"wallpaper", "/a.jpg"}};
        const QJsonObject ocean = presets::dressed(before, "Ocean", false, QColor(ACCENTS[0]));
        QCOMPARE(ocean, (QJsonObject{{"radius", 8}, {"preset", "Ocean"}, {"accent", "#1c71d8"}, {"bubble_mine", "#d0e3fa"}, {"bubble_theirs", "#ffffff"}, {"background", "#e8f0fa"}}));
        const QJsonObject night = presets::worn(ocean, true, QColor(ACCENTS[0]));
        QCOMPARE(colors(night), QStringList({"#1c71d8", "#1a5fb4", "#263a52", "#101a26"}));
        QCOMPARE(presets::worn(night, false, QColor(ACCENTS[0])), ocean);
        // Those of the system are no theme.
        QCOMPARE(presets::dressed(ocean, "System", true, QColor(ACCENTS[0])), (QJsonObject{{"radius", 8}}));
        // And so it is on show: what is kept stays as it was chosen.
        theme_->set("scheme", "light");
        theme_->applyPreset("Forest");
        QCOMPARE(color("background").name(), "#e9f4ed");
        QCOMPARE(kept()["preset"].toString(), "Forest");
        const QJsonObject chosen = kept();
        QCOMPARE(colors(chosen), QStringList({"#26a269", "#cdeed9", "#ffffff", "#e9f4ed"}));
        theme_->set("scheme", "dark");
        QCOMPARE(color("mine").name(), "#1f7a4f");
        QCOMPARE(color("background").name(), "#0f1a14");
        QCOMPARE(theme_->look()["background"].toString(), "#0f1a14");
        QCOMPARE(colors(kept()), colors(chosen));
        // It is there the next time.
        theme_.reset();
        theme_ = std::make_unique<Theme>();
        QCOMPARE(color("theirs").name(), "#24382d");
        theme_->applyPreset("Nothing");
        QCOMPARE(kept()["preset"].toString(), "Forest");
    }

    void aColourThatIsPickedLeavesTheTheme()
    {
        const QColor blue(ACCENTS[0]);
        const QJsonObject ocean = presets::dressed({}, "Ocean", false, blue);
        // The others are those that were on show, in the dark here.
        QJsonObject look = presets::recolored(ocean, true, blue, "bubble_theirs", "#445566");
        QCOMPARE(preset(look), "");
        QCOMPARE(colors(look), QStringList({"#1c71d8", "#1a5fb4", "#445566", "#101a26"}));
        // Also one that goes back to the default.
        look = presets::recolored(ocean, false, blue, "background", {});
        QCOMPARE(preset(look), "");
        QCOMPARE(colors(look), QStringList({"#1c71d8", "#d0e3fa", "#ffffff", ""}));
        // Without a theme only that one changes.
        QCOMPARE(presets::recolored({}, false, blue, "accent", "#112233"), (QJsonObject{{"accent", "#112233"}}));
        // And so it is kept.
        theme_->set("scheme", "dark");
        theme_->applyPreset("Ocean");
        theme_->set("bubble_theirs", "#445566");
        QVERIFY(kept().contains("preset") && kept()["preset"].isNull());
        QCOMPARE(colors(kept()), QStringList({"#1c71d8", "#1a5fb4", "#445566", "#101a26"}));
        theme_->set("scheme", "light");
        QCOMPARE(color("background").name(), "#101a26");
    }

    void ownBubblesCanHaveTheWholeAccent()
    {
        const QColor blue(ACCENTS[0]);
        const QJsonObject solid = presets::dressed({{"accent", "#112233"}}, "Solid", false, blue);
        // It is that of the system, or a little less of it for white to read.
        QCOMPARE(solid, (QJsonObject{{"preset", "Solid"}, {"bubble_mine", "#3077cd"}}));
        QCOMPARE(colors(presets::worn(solid, true, QColor("#9141ac")))[1], "#9141ac");
        for (const char *system : ACCENTS)
            QCOMPARE(shades::textOn(QColor(colors(presets::worn(solid, true, QColor(system)))[1])), QColor(Qt::white));
        // Another accent goes on with it, and any other colour does not.
        const QJsonObject pink = presets::recolored(solid, false, blue, "accent", "#a51d2d");
        QCOMPARE(preset(pink), "Solid");
        QCOMPARE(colors(pink)[1], "#a51d2d");
        QCOMPARE(presets::recolored(pink, false, blue, "accent", {}), solid);
        const QJsonObject look = presets::recolored(solid, false, blue, "bubble_theirs", "#445566");
        QCOMPARE(preset(look), "");
        QCOMPARE(colors(look)[1], "#3077cd");
    }

    void aThemeIsKnownByItsColours()
    {
        const QColor blue(ACCENTS[0]);
        const auto of = [&](const QJsonValue &name, const QStringList &colors) {
            return presets::settled({{"preset", name}, {"accent", colors[0]}, {"bubble_mine", colors[1]}, {"bubble_theirs", colors[2]}, {"background", colors[3]}}, blue);
        };
        const QStringList forest{"#26a269", "#1f7a4f", "#24382d", "#0f1a14"};
        // As a version wrote it that had no names, and the one that had other
        // colours then.
        QCOMPARE(preset(of({}, forest)), "Forest");
        QCOMPARE(preset(of({}, {"#e01b6a", "#b5154f", "#fbe3ec", "#fff5f8"})), "Rose");
        // The name of another one was left there by who does not know of it.
        QCOMPARE(preset(of("Ocean", forest)), "Forest");
        QCOMPARE(preset(of("Forest", {forest[0], forest[1], forest[2], "#123456"})), "");
        QCOMPARE(preset(presets::settled({{"preset", "Ocean"}}, blue)), "");
        // What the version after this one may have stays as it is.
        const QJsonObject later = of("Aurora", {"#111111", "#222222", "#333333", "#444444"});
        QCOMPARE(preset(later), "Aurora");
        QCOMPARE(presets::worn(later, true, blue), later);
        // An own bubble that was changed there has not the accent any more.
        const auto solid = [&](const QJsonValue &accent, const QString &mine, const QColor &system) {
            return preset(presets::settled({{"preset", "Solid"}, {"accent", accent}, {"bubble_mine", mine}}, system));
        };
        QCOMPARE(solid("#a51d2d", "#a51d2d", blue), "Solid");
        QCOMPARE(solid({}, "#3077cd", blue), "Solid");
        QCOMPARE(solid("#a51d2d", "#112233", blue), "");
        // Nor has it that of the system, though none is chosen. That one may have
        // changed since, and may be one that is not known here.
        QCOMPARE(solid({}, "#c01c28", blue), "");
        for (const char *accent : ACCENTS)
            QCOMPARE(solid({}, shades::solid(QColor(accent)).name(), blue), "Solid");
        const QColor own("#3daee9");
        QCOMPARE(solid({}, shades::solid(own).name(), own), "Solid");
        QCOMPARE(solid({}, shades::solid(own).name(), blue), "");
        // Every one of them is known again as it was saved.
        for (const QString &name : presets::names())
            for (const bool dark : {true, false}) {
                const QJsonObject look = presets::dressed({}, name, dark, blue);
                QCOMPARE(presets::settled(look, blue), look);
            }
    }

    // Whatever is written meanwhile, and though its colours in the file are those
    // of the accent it was chosen with. Neither of the two is one that every
    // program knows.
    void theOneThatGoesWithTheSystemStaysWhileThatChanges()
    {
        const QColor before("#3daee9"), after("#1abc9c"), last("#c678dd");
        const auto isSolid = [this](const QColor &accent) { return color("mine") == shades::solid(accent) && theme_->look()["preset"].toString() == "Solid"; };
        change(before);
        theme_->applyPreset("Solid");
        QVERIFY(isSolid(before));
        const QJsonObject chosen = kept();
        QCOMPARE(colors(chosen)[1], shades::solid(before).name());
        // Another file of the folder, as the daemon has one there.
        write("daemon.json", "{}");
        change(after);
        QVERIFY(isSolid(after));
        write("daemon.json", "{ }");
        QVERIFY(isSolid(after));
        // One more choice, made here.
        theme_->set("text_percent", 120);
        QTest::qWait(50);
        QVERIFY(isSolid(after));
        QCOMPARE(preset(kept()), "Solid");
        change(last);
        QVERIFY(isSolid(last));
        // And one that was made in the other interface.
        QJsonObject look = kept();
        look["text_percent"] = 130;
        write("appearance.json", QJsonDocument(look).toJson());
        QCOMPARE(theme_->messageScale(), 1.3);
        QVERIFY(isSolid(last));
        // Also right after the start.
        change(before);
        start(QJsonDocument(chosen).toJson());
        QVERIFY(isSolid(before));
        write("daemon.json", "{}");
        change(after);
        QVERIFY(isSolid(after));
        // It goes when its bubble is given another colour there.
        look = kept();
        look["bubble_mine"] = "#c01c28";
        write("appearance.json", QJsonDocument(look).toJson());
        QCOMPARE(color("mine").name(), "#c01c28");
        QVERIFY(!theme_->look().contains("preset"));
    }

    void whatIsSavedHereIsNoChangeWhenItIsRead()
    {
        for (const char *name : {"Solid", "Ocean", "System"}) {
            QSignalSpy told(theme_.get(), &Theme::changed);
            theme_->applyPreset(name);
            theme_->set("radius", 9);
            const qsizetype many = told.size();
            write("daemon.json", "{}");
            QCOMPARE(told.size(), many);
        }
    }

    void whatWasChosenElsewhereIsTakenOver()
    {
        const QJsonObject forest{{"accent", "#26a269"}, {"bubble_mine", "#1f7a4f"}, {"bubble_theirs", "#24382d"}, {"background", "#0f1a14"}, {"scheme", "light"}, {"other", QJsonArray{1}}};
        start(QJsonDocument(forest).toJson());
        QCOMPARE(color("background").name(), "#e9f4ed");
        theme_->set("radius", 9);
        QCOMPARE(kept()["preset"].toString(), "Forest");
        QCOMPARE(kept()["other"], QJsonValue(QJsonArray{1}));
        // A file without the choices of this version gets them as they are used.
        QCOMPARE(kept()["pattern"].toString(), "dots");
        QCOMPARE(kept()["tails"].toString(), "corner");
        QCOMPARE(kept()["time_always"], QJsonValue(false));
    }

    void wordsNotKnownYetLoseNothing()
    {
        start(R"({"radius":8,"tails":"wavy","time_always":"often","pattern":"stripes"})");
        QCOMPARE(theme_->radius(), 8);
        QVERIFY(!theme_->drawnTails() && !theme_->timeAlways());
        QCOMPARE(theme_->pattern(), "dots");
        start(R"({"tails":"drawn","time_always":true,"pattern":"none"})");
        QVERIFY(theme_->drawnTails() && theme_->timeAlways());
        QCOMPARE(theme_->pattern(), "none");
        theme_->set("time_always", false);
        theme_->set("tails", "corner");
        theme_->set("pattern", "doodles");
        QCOMPARE(kept()["time_always"], QJsonValue(false));
        QVERIFY(!theme_->drawnTails() && !theme_->timeAlways());
        QCOMPARE(kept()["pattern"].toString(), "doodles");
    }

    void whatIsBehindAConversationGoesWithTheChoices()
    {
        for (const char *scheme : {"light", "dark"}) {
            theme_->set("scheme", scheme);
            const bool dark = *scheme == 'd';
            theme_->set("pattern", QVariant());
            const QColor window = color("window");
            // A little of the accent, and dots over it.
            QCOMPARE(color("background"), shades::mix(window, color("accent"), 0.05));
            QCOMPARE(theme_->tile(), QString("image://pattern/dots/%1").arg(dark ? "dark" : "light"));
            QCOMPARE(theme_->tileSide(), 22);
            theme_->set("pattern", "doodles");
            QCOMPARE(theme_->tile(), QString("image://pattern/doodles/%1").arg(dark ? "dark" : "light"));
            QCOMPARE(theme_->tileSide(), 240);
            // Without a pattern it is the window again.
            theme_->set("pattern", "none");
            QCOMPARE(color("background"), window);
            QCOMPARE(theme_->tile(), "");
            // A picture takes the place of both.
            theme_->set("pattern", "doodles");
            theme_->set("wallpaper", "/a.jpg");
            QCOMPARE(color("background"), window);
            QCOMPARE(theme_->tile(), "");
            theme_->set("wallpaper", QVariant());
            // A colour that was chosen stays as it is, and the pattern is drawn
            // for that and not for the interface.
            theme_->set("background", dark ? "#fff5f8" : "#101a26");
            QCOMPARE(color("background").name(), dark ? "#fff5f8" : "#101a26");
            QCOMPARE(theme_->tile(), QString("image://pattern/doodles/%1").arg(dark ? "light" : "dark"));
            theme_->applyPreset("System");
        }
    }

    void whatWasReadIsToldFromWhatArrived()
    {
        // Both ticks are of the same shape, so it is their colour that says it.
        for (const char *scheme : {"light", "dark"}) {
            theme_->set("scheme", scheme);
            for (const QString &preset : presets::names())
                for (const char *system : ACCENTS) {
                    theme_->applyPreset(preset);
                    // Those that have none of their own go with that one.
                    if (!presets::accent(preset).isValid())
                        theme_->set("accent", system);
                    const QByteArray where = QByteArray(scheme) + ' ' + preset.toUtf8() + ' ' + system;
                    apart(color("accent"), color("mine"), 1.45, where);
                    QCOMPARE(color("mineRead"), shades::ticks(color("accent"), color("mine")).read);
                    QCOMPARE(color("mineArrived"), shades::ticks(color("accent"), color("mine")).arrived);
                    // Under a sticker they stand on a plate.
                    apart(color("accent"), color("plate"), 1.4, where + " plate");
                }
        }
        // Whatever colours somebody chooses.
        for (const QColor &on : many())
            for (const QColor &accent : many())
                apart(accent, on, 1.4, "chosen");
        // An accent that has to be nearly white is white, and any other keeps its
        // colour.
        QCOMPARE(shades::ticks(QColor("#1c71d8"), QColor("#1a5fb4")).read, QColor(Qt::white));
        QCOMPARE(shades::ticks(QColor("#1c71d8"), QColor("#d0e3fa")).read, shades::readable(QColor("#1c71d8"), QColor("#d0e3fa")));
    }

    void everyReadyMadeThemeReadsOnItsBackground()
    {
        for (const char *scheme : {"light", "dark"}) {
            theme_->set("scheme", scheme);
            for (const QString &preset : presets::names()) {
                theme_->applyPreset(preset);
                for (const auto &[text, on] : {std::pair("onMine", "mine"), std::pair("onTheirs", "theirs"), std::pair("onBackground", "background"), std::pair("onPlate", "plate"),
                         // The time is a little faint, but where that would not
                         // read.
                         std::pair("mineDim", "mine"), std::pair("theirsDim", "theirs"), std::pair("plateDim", "plate")}) {
                    const qreal ratio = contrast(color(text), color(on));
                    QVERIFY2(ratio >= 4.5, (QByteArray(scheme) + ' ' + preset.toUtf8() + ' ' + text + ' ' + QByteArray::number(ratio)).constData());
                }
                // A bubble is told from what is behind it.
                QVERIFY(color("theirsEdge") != color("theirs") && color("theirs") != color("background") && color("mine") != color("background"));
            }
        }
    }

    void aReadyMadeThemeIsDrawnWithItsColours()
    {
        const auto drawn = [this](const char *name) {
            const QVariantList all = theme_->presets();
            for (const QVariant &one : all)
                if (const QVariantMap theme = one.toMap(); theme["name"] == QLatin1String(name))
                    return QStringList{theme["background"].value<QColor>().name(), theme["theirs"].value<QColor>().name(), theme["mine"].value<QColor>().name()};
            return QStringList();
        };
        theme_->set("scheme", "light");
        QCOMPARE(drawn("Ocean"), QStringList({"#e8f0fa", "#ffffff", "#d0e3fa"}));
        // Whatever else was chosen is in none of them, and each is as it is worn.
        for (const char *scheme : {"light", "dark"}) {
            theme_->set("scheme", scheme);
            for (const QString &name : presets::names()) {
                theme_->applyPreset(name);
                QCOMPARE(drawn(name.toUtf8()), QStringList({color("background").name(), color("theirs").name(), color("mine").name()}));
            }
            const QStringList ocean = drawn("Ocean");
            theme_->set("wallpaper", "/a.jpg");
            theme_->set("bubble_mine", "#123456");
            QCOMPARE(drawn("Ocean"), ocean);
            theme_->restore();
        }
    }

    void theThemeThatIsWornIsMarked()
    {
        QCOMPARE(theme_->worn(), "System");
        theme_->applyPreset("Ocean");
        QCOMPARE(theme_->worn(), "Ocean");
        // Also when it is chosen again.
        theme_->applyPreset("Ocean");
        QCOMPARE(theme_->worn(), "Ocean");
        theme_->set("bubble_mine", "#123456");
        QCOMPARE(theme_->worn(), "");
        theme_->applyPreset("System");
        QCOMPARE(theme_->worn(), "System");
        // What is no colour is no part of a theme.
        theme_->set("tails", "drawn");
        QCOMPARE(theme_->worn(), "System");
    }

    void aPictureIsDimmed()
    {
        QCOMPARE(theme_->wallpaperDim(), 0);
        for (const auto &[written, dim] : {std::pair("20", 20), std::pair("60", 60), std::pair("200", 60), std::pair("-3", 0), std::pair("\"much\"", 0), std::pair("12.5", 0), std::pair("null", 0)}) {
            start(QByteArray("{\"dim\": ") + written + "}");
            QCOMPARE(theme_->wallpaperDim(), dim);
        }
        theme_->set("dim", 35);
        QCOMPARE(theme_->wallpaperDim(), 35);
        QCOMPARE(kept()["dim"].toInt(), 35);
        theme_->set("dim", 90);
        QCOMPARE(kept()["dim"].toInt(), 60);
        // It waits for a picture, and is no other one with each.
        theme_->set("wallpaper", "/a.jpg");
        QCOMPARE(theme_->wallpaperDim(), 60);
    }

    void everythingGoesBackToWhatItWas()
    {
        // As it is kept by who chose nothing.
        theme_->set("scheme", "system");
        const QVariantMap usual = theme_->look();
        // Something else for every one there is.
        const QJsonObject chosen{{"scheme", "dark"}, {"text_percent", 130}, {"motion", "off"}, {"network_mark", "edge"}, {"compact", true}, {"pattern", "doodles"}, {"tails", "drawn"},
            {"time_always", true}, {"accent", "#111111"}, {"bubble_mine", "#222222"}, {"bubble_theirs", "#333333"}, {"background", "#444444"}, {"wallpaper", "/a.jpg"},
            {"dim", 30}, {"radius", 4}, {"media_motion", "never"}, {"preset", "Aurora"}, {"later", "kept"}};
        start(QJsonDocument(chosen).toJson());
        QCOMPARE(theme_->wallpaperDim(), 30);
        QSignalSpy told(theme_.get(), &Theme::changed);
        theme_->restore();
        QVERIFY(!told.isEmpty());
        const QJsonObject after = kept();
        for (auto it = chosen.begin(); it != chosen.end(); ++it)
            if (it.key() != QLatin1String("later"))
                QVERIFY2(after[it.key()] != it.value(), qPrintable(it.key()));
        // What only another version knows stays.
        QCOMPARE(after["later"], "kept");
        QCOMPARE(after.keys().size(), chosen.size());
        QCOMPARE(theme_->wallpaper(), "");
        QCOMPARE(theme_->radius(), 16);
        QCOMPARE(theme_->messageScale(), 1.0);
        QCOMPARE(theme_->worn(), "System");
        QVariantMap now = theme_->look();
        now.remove("later");
        QCOMPARE(now, usual);
    }

    void aChosenCornerKeepsTheGroupsAndTheTail()
    {
        for (const auto &[radius, joined, tail] : {std::tuple(28, 6, 2), std::tuple(16, 6, 2), std::tuple(8, 6, 2), std::tuple(4, 4, 2), std::tuple(1, 1, 1), std::tuple(0, 0, 0)}) {
            const auto at = [&, radius = radius](bool begins, bool ends, bool mine) { return Theme::corners(radius, false, begins, ends, mine); };
            // The others' have it at the left, and the user's own at the right.
            QCOMPARE(at(true, true, false), QList<int>({radius, radius, tail, radius}));
            QCOMPARE(at(true, false, false), QList<int>({radius, radius, joined, radius}));
            QCOMPARE(at(false, false, false), QList<int>({joined, radius, joined, radius}));
            QCOMPARE(at(false, true, false), QList<int>({joined, radius, tail, radius}));
            QCOMPARE(at(true, true, true), QList<int>({radius, radius, radius, tail}));
            QCOMPARE(at(false, false, true), QList<int>({radius, joined, radius, joined}));
        }
        // A tail that is drawn goes on from a corner without any roundness.
        QCOMPARE(Theme::corners(16, true, true, true, true), QList<int>({16, 16, 16, 0}));
        QCOMPARE(Theme::corners(16, true, true, false, true), QList<int>({16, 16, 16, 6}));
    }

    void picturesFollowTheCornersOfTheirBubble()
    {
        const auto alone = [](int radius, bool begins, bool ends) { return Theme::within(Theme::corners(radius, false, begins, ends, true), album::Every); };
        QCOMPARE(alone(20, true, true), QList<int>({17, 17, 17, 0}));
        QCOMPARE(alone(2, true, true), QList<int>({0, 0, 0, 0}));
        // Where two bubbles meet they are smaller as well.
        QCOMPARE(alone(20, false, false), QList<int>({17, 3, 17, 3}));
        QCOMPARE(alone(20, false, true), QList<int>({17, 3, 17, 0}));
        // In an album only the corners of all of it are round.
        QCOMPARE(Theme::within({20, 20, 20, 6}, album::TopLeft | album::BottomRight), QList<int>({17, 0, 0, 3}));
        QCOMPARE(Theme::within({20, 20, 20, 6}, 0), QList<int>({0, 0, 0, 0}));
    }

    // Whatever is behind it, a bubble is solid with a text that reads on it:
    // in every ready-made theme, and on light and dark backgrounds.
    void everythingReadsOnLightAndDark()
    {
        const auto reads = [this](const QByteArray &where) {
            for (const auto &[text, on] : {std::pair("onMine", "mine"), std::pair("onTheirs", "theirs"), std::pair("onPlate", "plate")}) {
                QVERIFY2(color(on).alpha() == 255, where.constData());
                const qreal ratio = contrast(color(text), color(on));
                QVERIFY2(ratio >= 4.5, (where + ": " + on + ' ' + QByteArray::number(ratio)).constData());
            }
        };
        for (const char *scheme : {"light", "dark"}) {
            theme_->set("scheme", scheme);
            for (const char *wallpaper : {"", "/home/user/Pictures/sea.jpg"}) {
                const QByteArray where = QByteArray(scheme) + ' ' + wallpaper + ' ';
                for (const QString &preset : presets::names()) {
                    theme_->applyPreset(preset);
                    theme_->set("wallpaper", *wallpaper ? QVariant(wallpaper) : QVariant());
                    reads(where + preset.toUtf8());
                }
                theme_->applyPreset("System");
                for (const char *background : {"#dbeafe", "#dcf8c6", "#ffffff", "#17171a", "#000000"}) {
                    theme_->set("background", background);
                    theme_->set("wallpaper", *wallpaper ? QVariant(wallpaper) : QVariant());
                    reads(where + background);
                }
            }
        }
    }

    void contrastIsThatOfTheGuidelines()
    {
        QCOMPARE(qRound(shades::contrast(Qt::black, Qt::white)), 21);
        QCOMPARE(shades::contrast(Qt::red, Qt::red), 1.0);
        // From the examples that go with them.
        QVERIFY(std::abs(shades::contrast(QColor("#767676"), Qt::white) - 4.54) < 0.01);
        QVERIFY(std::abs(shades::contrast(Qt::white, QColor("#767676")) - 4.54) < 0.01);
    }

    void aColourIsChangedOnlyAsFarAsItHasToBe()
    {
        // One that reads stays as it is.
        QCOMPARE(shades::readable(QColor("#1c71d8"), Qt::white), QColor("#1c71d8"));
        // Darker on what is light, lighter on what is dark.
        for (const auto &[color, on] : {std::pair("#ffff00", "#ffffff"), std::pair("#3584e4", "#d7e6fa"), std::pair("#101080", "#000000")}) {
            const QColor out = shades::readable(QColor(color), QColor(on));
            QVERIFY2(contrast(out, QColor(on)) >= 4.5, on);
            QCOMPARE(out.lightnessF() < QColor(color).lightnessF(), QColor(on).lightnessF() > 0.6);
        }
        // Not even white reads on this one.
        QVERIFY(contrast(shades::readable(QColor("#26a269"), QColor("#26a269")), QColor("#26a269")) >= 4.5);
    }

    void bubblesGetAnAccentOfTheirOwn()
    {
        for (const char *scheme : {"light", "dark"}) {
            theme_->set("scheme", scheme);
            for (const char *accent : {"#3584e4", "#ffd400", "#26a269", "#e01b24", "#241f31", "#ffffff"}) {
                theme_->set("accent", accent);
                for (const auto &[ink, on] : {std::pair("mineAccent", "mine"), std::pair("theirsAccent", "theirs"), std::pair("backgroundAccent", "background")}) {
                    const qreal ratio = contrast(color(ink), color(on));
                    QVERIFY2(ratio >= 4.5, (QByteArray(scheme) + ' ' + accent + ' ' + ink + ' ' + QByteArray::number(ratio)).constData());
                }
            }
        }
    }

    void namesHaveColoursThatReadWhereverTheyStand()
    {
        const auto reads = [this](const QByteArray &where) {
            for (const char *on : {"mine", "theirs", "plate", "background"}) {
                const QColor ground = color(on);
                for (int n = 0; n < senders::COLORS; ++n) {
                    const QColor name = Theme::senderColor(n, ground), quoted = Theme::senderColor(n, ground, true);
                    QVERIFY2(contrast(name, ground) >= 4.5 && contrast(quoted, ground) >= 4.5, (where + ' ' + on + ' ' + QByteArray::number(n)).constData());
                }
            }
        };
        for (const char *scheme : {"light", "dark"}) {
            theme_->set("scheme", scheme);
            for (const QString &preset : presets::names()) {
                theme_->applyPreset(preset);
                reads(QByteArray(scheme) + ' ' + preset.toUtf8());
            }
        }
        // On a plain bubble they are the ones that were chosen.
        const char *light[] = {"#1a5fb4", "#1b7a4f", "#8f5400", "#a51d2d", "#813d9c", "#63452c", "#0f6e7c", "#b5154f"};
        const char *dark[] = {"#99c1f1", "#8ff0a4", "#f9d56e", "#f8a5a0", "#dc8add", "#d9b99b", "#7fd6e0", "#f7a0c0"};
        for (int n = 0; n < senders::COLORS; ++n) {
            QCOMPARE(Theme::senderColor(n, Qt::white).name(), light[n]);
            QCOMPARE(Theme::senderColor(n, Qt::white, true).name(), light[n]);
            QCOMPARE(Theme::senderColor(n, QColor("#36363a")).name(), dark[n]);
        }
    }

    void oneMarkOfTheNetworkIsSeen()
    {
        QVERIFY(!theme_->networkEdge());
        theme_->set("network_mark", "edge");
        QVERIFY(theme_->networkEdge());
        QCOMPARE(kept()["network_mark"].toString(), "edge");
        // It is there the next time.
        theme_.reset();
        theme_ = std::make_unique<Theme>();
        QVERIFY(theme_->networkEdge());
        // One of another version is the usual one.
        theme_->set("network_mark", "sparkle");
        QVERIFY(!theme_->networkEdge());
        theme_->set("network_mark", QVariant());
        QVERIFY(!theme_->networkEdge());
        QCOMPARE(kept()["network_mark"].toString(), "badge");
    }

    void theListIsCompactWhenTheFileSaysSo()
    {
        QVERIFY(!theme_->compact());
        theme_->set("compact", true);
        QVERIFY(theme_->compact());
        // What another version or a hand wrote is no answer to it.
        for (const auto &[written, compact] : {std::pair(R"({"compact":true})", true), std::pair("{}", false), std::pair(R"({"compact":false})", false),
                 std::pair(R"({"compact":"yes"})", false), std::pair(R"({"compact":null})", false)}) {
            start(written);
            QCOMPARE(theme_->compact(), compact);
        }
    }

    // A background of a middling lightness gets white text, as in the other
    // interface, which reads the same file. On some of them that is faint.
    void aMiddlingBackgroundFollowsTheRuleOfBothInterfaces()
    {
        theme_->set("background", "#26a269");
        QCOMPARE(color("theirs").name(), "#3cab78");
        QCOMPARE(color("onTheirs"), QColor(Qt::white));
        QCOMPARE(color("onBackground"), QColor(Qt::white));
    }

    // Nothing is known of what a picture has where: its colours are the ones
    // of the window, whatever background was chosen before it.
    void overAPictureTheColoursAreThoseOfTheWindow()
    {
        theme_->set("scheme", "dark");
        theme_->set("pattern", "none");
        const QColor mine = color("mine"), theirs = color("theirs");
        theme_->set("pattern", "dots");
        theme_->set("background", "#fff5f8");
        QVERIFY(color("mine") != mine);
        theme_->set("wallpaper", "/home/user/Pictures/sea.jpg");
        QCOMPARE(color("mine"), mine);
        QCOMPARE(color("theirs"), theirs);
        QCOMPARE(color("onTheirs"), color("text"));
        QCOMPARE(color("plate"), color("window"));
        QCOMPARE(color("onPlate"), color("text"));
    }
};

CONFLUENCE_TEST(ThemeTest, "theme")
#include "theme.moc"
