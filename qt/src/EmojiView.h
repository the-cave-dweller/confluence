// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QAbstractListModel>
#include <QStringList>
#include <QVariantList>

// The emoji there are to choose from, as a model: those of a group, or those a
// word finds, in either language of the interface. They are in emoji.txt.
class EmojiView : public QAbstractListModel
{
    Q_OBJECT
    // [{id, title, sign}]
    Q_PROPERTY(QVariantList groups READ groups CONSTANT)
    Q_PROPERTY(QString group READ group WRITE setGroup NOTIFY changed)
    Q_PROPERTY(QString query READ query WRITE setQuery NOTIFY changed)
public:
    enum Role { EmojiRole = Qt::UserRole + 1, NameRole };

    explicit EmojiView(QObject *parent = nullptr);

    QVariantList groups() const;
    QString group() const { return group_; }
    void setGroup(const QString &group);
    QString query() const { return query_; }
    void setQuery(const QString &query);
    // The same one in every colour of skin, the plain one first. Empty for one
    // without any.
    Q_INVOKABLE QStringList tones(const QString &emoji) const;

    int rowCount(const QModelIndex &parent = {}) const override { return parent.isValid() ? 0 : int(shown_.size()); }
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    struct Emoji {
        QString sign, group;
        // What it is called, in English and in Spanish.
        QString english, spanish;
        // It is somebody, or a part of somebody.
        bool toned = false;
        // The words it is found by, without accents.
        QStringList words;
    };
    static const QList<Emoji> &all();
    // Lower case and without accents.
    static QString folded(const QString &text);

Q_SIGNALS:
    void changed();

private:
    void fill();

    QString group_, query_;
    // Places in `all`.
    QList<int> shown_;
};
