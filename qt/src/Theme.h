// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QColor>
#include <QFileSystemWatcher>
#include <QJsonObject>
#include <QObject>
#include <QVariantList>

// `Theme` in QML: the look the user chose, kept in the file the GTK interface
// uses too, over the colours of the desktop.
class Theme : public QObject
{
    Q_OBJECT
    Q_PROPERTY(bool dark MEMBER dark_ NOTIFY changed)
    Q_PROPERTY(QColor window MEMBER window_ NOTIFY changed)
    Q_PROPERTY(QColor card MEMBER card_ NOTIFY changed)
    Q_PROPERTY(QColor text MEMBER text_ NOTIFY changed)
    Q_PROPERTY(QColor dim MEMBER dim_ NOTIFY changed)
    Q_PROPERTY(QColor line MEMBER line_ NOTIFY changed)
    Q_PROPERTY(QColor hover MEMBER hover_ NOTIFY changed)
    Q_PROPERTY(QColor press MEMBER press_ NOTIFY changed)
    Q_PROPERTY(QColor accent MEMBER accent_ NOTIFY changed)
    Q_PROPERTY(QColor onAccent MEMBER onAccent_ NOTIFY changed)
    // The accent as text: lighter on dark, darker on light.
    Q_PROPERTY(QColor accentText MEMBER accentText_ NOTIFY changed)
    Q_PROPERTY(QColor mine MEMBER mine_ NOTIFY changed)
    Q_PROPERTY(QColor onMine MEMBER onMine_ NOTIFY changed)
    Q_PROPERTY(QColor theirs MEMBER theirs_ NOTIFY changed)
    Q_PROPERTY(QColor onTheirs MEMBER onTheirs_ NOTIFY changed)
    // The line around a bubble of the others, which can be as light as what is
    // behind it.
    Q_PROPERTY(QColor theirsEdge MEMBER theirsEdge_ NOTIFY changed)
    Q_PROPERTY(QColor background MEMBER background_ NOTIFY changed)
    // The accent as text inside a bubble of the user's own, inside one of the
    // others', and straight on the background, where stickers stand.
    Q_PROPERTY(QColor mineAccent MEMBER mineAccent_ NOTIFY changed)
    Q_PROPERTY(QColor theirsAccent MEMBER theirsAccent_ NOTIFY changed)
    Q_PROPERTY(QColor backgroundAccent MEMBER backgroundAccent_ NOTIFY changed)
    // The time of a message, and what else is a little faint in a bubble.
    Q_PROPERTY(QColor mineDim MEMBER mineDim_ NOTIFY changed)
    Q_PROPERTY(QColor theirsDim MEMBER theirsDim_ NOTIFY changed)
    // The signs for how far a message of the user got, on its bubble and on the
    // plate that stands for it: one that only arrived, and one that was read.
    Q_PROPERTY(QColor mineArrived MEMBER mineArrived_ NOTIFY changed)
    Q_PROPERTY(QColor mineRead MEMBER mineRead_ NOTIFY changed)
    Q_PROPERTY(QColor plateArrived MEMBER plateArrived_ NOTIFY changed)
    Q_PROPERTY(QColor plateRead MEMBER plateRead_ NOTIFY changed)
    // What is written straight on the background.
    Q_PROPERTY(QColor onBackground MEMBER onBackground_ NOTIFY changed)
    // Under the lines that stand on it: the days, and what happened in a chat.
    Q_PROPERTY(QColor plate MEMBER plate_ NOTIFY changed)
    Q_PROPERTY(QColor onPlate MEMBER onPlate_ NOTIFY changed)
    Q_PROPERTY(QColor plateDim MEMBER plateDim_ NOTIFY changed)
    Q_PROPERTY(QColor error MEMBER error_ NOTIFY changed)
    Q_PROPERTY(QColor success MEMBER success_ NOTIFY changed)
    Q_PROPERTY(QColor warning MEMBER warning_ NOTIFY changed)
    Q_PROPERTY(QString wallpaper READ wallpaper NOTIFY changed)
    // How much darker that is made, in percent.
    Q_PROPERTY(int wallpaperDim READ wallpaperDim NOTIFY changed)
    // The pattern that was chosen for the background: `none`, `dots` or
    // `doodles`. The address of its tile, which is empty while none is seen, and
    // the side of that.
    Q_PROPERTY(QString pattern READ pattern NOTIFY changed)
    Q_PROPERTY(QString tile READ tile NOTIFY changed)
    Q_PROPERTY(int tileSide READ tileSide NOTIFY changed)
    // Factor of the text of messages.
    Q_PROPERTY(qreal messageScale READ messageScale NOTIFY changed)
    Q_PROPERTY(int radius READ radius NOTIFY changed)
    // Whether the tail of a bubble is drawn outside of it, and is not only a
    // corner.
    Q_PROPERTY(bool drawnTails READ drawnTails NOTIFY changed)
    // Whether every message has its time, and not only the last of those that
    // one person sent in a row.
    Q_PROPERTY(bool timeAlways READ timeAlways NOTIFY changed)
    // Whether the network of a chat is a strip of its colour at the side of
    // the row, and not a mark on its picture.
    Q_PROPERTY(bool networkEdge READ networkEdge NOTIFY changed)
    // Whether the rows of the chat list are lower.
    Q_PROPERTY(bool compact READ compact NOTIFY changed)
    // Sizes of text, in pixels, from the font of the desktop.
    Q_PROPERTY(int fontSize MEMBER fontSize_ NOTIFY changed)
    Q_PROPERTY(int small MEMBER small_ NOTIFY changed)
    // How much of its text's colour a quote has over the bubble it is in.
    Q_PROPERTY(qreal quoteTint READ quoteTint CONSTANT)
    // The settings themselves, by the names of the file; unset ones are
    // missing. The colours are those of the ready-made theme, if there is one, as
    // it is in the light or in the dark.
    Q_PROPERTY(QVariantMap look READ look NOTIFY changed)
    // [{name, title, background, theirs, mine}], with the colours that a
    // conversation has in each as the interface is now.
    Q_PROPERTY(QVariantList presets READ presets NOTIFY changed)
    // The one of those that is worn. Empty with colours of the user's own.
    Q_PROPERTY(QString worn READ worn NOTIFY changed)

public:
    explicit Theme(QObject *parent = nullptr);

    QString wallpaper() const { return wallpaperOf(look_); }
    int wallpaperDim() const;
    // As dark as a picture can be made.
    static constexpr int MOST_DIM = 60;
    qreal messageScale() const;
    int radius() const;
    QString pattern() const;
    QString tile() const;
    int tileSide() const;
    bool drawnTails() const { return look_["tails"].toString() == QLatin1String("drawn"); }
    bool networkEdge() const { return look_["network_mark"].toString() == QLatin1String("edge"); }
    // Off for anything that is no answer to it.
    bool compact() const { return look_["compact"].toBool(); }
    bool timeAlways() const { return look_["time_always"].toBool(); }
    static constexpr qreal quoteTint() { return 0.07; }
    QVariantMap look() const;
    QVariantList presets() const;
    QString worn() const;

    // How round the corners of a bubble are: the two above and the two below,
    // from left to right. Between those that belong together they are less so at
    // the side of who sent them, and the one at the last of them points there.
    // What is `drawn` outside of that one needs a corner to go on from.
    Q_INVOKABLE static QList<int> corners(int radius, bool drawn, bool begins, bool ends, bool mine);

    // Those of a picture in it, which lies a little inside. `which`: the ones
    // that are round, of `album::Corner`.
    Q_INVOKABLE static QList<int> within(const QList<int> &corners, int which);

    // Changes a setting and saves; `undefined` or null goes back to the
    // default.
    Q_INVOKABLE void set(const QString &key, const QVariant &value);
    Q_INVOKABLE void applyPreset(const QString &name);
    // Nothing is chosen any more, except for what only another version knows.
    Q_INVOKABLE void restore();

    // See `shades::readable`.
    Q_INVOKABLE static QColor readable(const QColor &color, const QColor &on);
    // One of the colours for the names of people, see `senders::colorOf`, as it
    // reads on the ground of a bubble, or in a quote on that.
    Q_INVOKABLE static QColor senderColor(int which, const QColor &ground, bool quoted = false);

Q_SIGNALS:
    void changed();

protected:
    bool eventFilter(QObject *object, QEvent *event) override;

private:
    // What a conversation has under it, and what is written on each.
    struct Grounds {
        QColor background, onBackground, plate, onPlate, mine, onMine, theirs, onTheirs;
    };
    // Those of a look with the colours of its theme, in the interface as it is.
    Grounds groundsOf(const QJsonObject &look, const QColor &accent) const;
    // The accent in use while none is chosen.
    static QColor systemAccent();
    static QString wallpaperOf(const QJsonObject &look) { return look["wallpaper"].toString(); }
    // Whether a pattern is seen: not under a picture.
    static bool patterned(const QJsonObject &look);
    // Reads the file; whether it says something else than what is in use.
    bool load();
    void save();
    void apply();

    QFileSystemWatcher watcher_;
    // As it is kept, and with the colours of its theme as they are now.
    QJsonObject look_, worn_;
    // Whether what was read has yet to be looked at for the theme it has.
    bool unsettled_ = false;
    bool dark_ = false, applying_ = false;
    QColor window_, card_, text_, dim_, line_, hover_, press_, accent_, onAccent_, accentText_, mine_, onMine_, theirs_, onTheirs_, theirsEdge_, mineAccent_, theirsAccent_, backgroundAccent_, mineDim_, theirsDim_, plateDim_,
        mineArrived_, mineRead_, plateArrived_, plateRead_, background_, onBackground_, plate_, onPlate_, error_, success_, warning_;
    int fontSize_ = 15, small_ = 13;
};
