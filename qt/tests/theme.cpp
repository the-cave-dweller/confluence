// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Theme.h"

#include "Paths.h"
#include "Senders.h"
#include "Tests.h"

#include <QFile>
#include <QJsonDocument>
#include <QJsonObject>
#include <cmath>

// The colours that follow from the user's.
class ThemeTest : public QObject
{
    Q_OBJECT
    std::unique_ptr<Theme> theme_;

    QColor color(const char *name) const { return theme_->property(name).value<QColor>(); }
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
    void cleanup() { theme_.reset(); }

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
        QCOMPARE(color("theirs"), card);
        QCOMPARE(color("onTheirs"), color("text"));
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
                for (const char *preset : {"System", "Ocean", "Forest", "Sunset", "Grape", "Rose", "Sand"}) {
                    theme_->applyPreset(preset);
                    theme_->set("wallpaper", *wallpaper ? QVariant(wallpaper) : QVariant());
                    reads(where + preset);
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
        QCOMPARE(qRound(Theme::contrast(Qt::black, Qt::white)), 21);
        QCOMPARE(Theme::contrast(Qt::red, Qt::red), 1.0);
        // From the examples that go with them.
        QVERIFY(std::abs(Theme::contrast(QColor("#767676"), Qt::white) - 4.54) < 0.01);
        QVERIFY(std::abs(Theme::contrast(Qt::white, QColor("#767676")) - 4.54) < 0.01);
    }

    void aColourIsChangedOnlyAsFarAsItHasToBe()
    {
        // One that reads stays as it is.
        QCOMPARE(Theme::readable(QColor("#1c71d8"), Qt::white), QColor("#1c71d8"));
        // Darker on what is light, lighter on what is dark.
        for (const auto &[color, on] : {std::pair("#ffff00", "#ffffff"), std::pair("#3584e4", "#d7e6fa"), std::pair("#101080", "#000000")}) {
            const QColor out = Theme::readable(QColor(color), QColor(on));
            QVERIFY2(contrast(out, QColor(on)) >= 4.5, on);
            QCOMPARE(out.lightnessF() < QColor(color).lightnessF(), QColor(on).lightnessF() > 0.6);
        }
        // Not even white reads on this one.
        QVERIFY(contrast(Theme::readable(QColor("#26a269"), QColor("#26a269")), QColor("#26a269")) >= 4.5);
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
            for (const char *on : {"mine", "theirs", "background"}) {
                const QColor ground = color(on);
                for (int n = 0; n < senders::COLORS; ++n) {
                    const QColor name = Theme::senderColor(n, ground), quoted = Theme::senderColor(n, ground, true);
                    QVERIFY2(contrast(name, ground) >= 4.5 && contrast(quoted, ground) >= 4.5, (where + ' ' + on + ' ' + QByteArray::number(n)).constData());
                }
            }
        };
        for (const char *scheme : {"light", "dark"}) {
            theme_->set("scheme", scheme);
            for (const char *preset : {"System", "Ocean", "Forest", "Sunset", "Grape", "Rose", "Sand"}) {
                theme_->applyPreset(preset);
                reads(QByteArray(scheme) + ' ' + preset);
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
        const auto kept = [] {
            QFile file(paths::configDir() + "/appearance.json");
            return file.open(QIODevice::ReadOnly) ? QJsonDocument::fromJson(file.readAll()).object() : QJsonObject();
        };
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
            theme_.reset();
            QFile file(paths::configDir() + "/appearance.json");
            QVERIFY(file.open(QIODevice::WriteOnly));
            file.write(written);
            file.close();
            theme_ = std::make_unique<Theme>();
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
        const QColor mine = color("mine"), theirs = color("theirs");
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
