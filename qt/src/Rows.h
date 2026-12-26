// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QAbstractListModel>
#include <QByteArrayList>
#include <QList>
#include <QVariant>

// A list whose rows have a key: what stays in it is moved or told anew, so that
// the item that shows it is the same one.
class Rows : public QAbstractListModel
{
    Q_OBJECT
public:
    struct Row {
        QString key;
        // In the order of the roles.
        QVariantList values;
    };

    Rows(const QByteArrayList &roles, QObject *parent);
    void show(const QList<Row> &rows);
    const QList<Row> &rows() const { return rows_; }

    int rowCount(const QModelIndex &parent = {}) const override { return parent.isValid() ? 0 : int(rows_.size()); }
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override { return roles_; }

private:
    QHash<int, QByteArray> roles_;
    QList<Row> rows_;
};
