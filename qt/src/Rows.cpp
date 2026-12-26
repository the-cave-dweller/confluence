// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Rows.h"

#include <QSet>

Rows::Rows(const QByteArrayList &roles, QObject *parent)
    : QAbstractListModel(parent)
{
    for (int i = 0; i < roles.size(); ++i)
        roles_.insert(Qt::UserRole + i, roles[i]);
}

QVariant Rows::data(const QModelIndex &index, int role) const
{
    return checkIndex(index, CheckIndexOption::IndexIsValid) ? rows_[index.row()].values.value(role - Qt::UserRole) : QVariant();
}

void Rows::show(const QList<Row> &rows)
{
    QSet<QString> kept;
    for (const Row &row : rows)
        kept.insert(row.key);
    for (int last = int(rows_.size()) - 1; last >= 0; --last) {
        if (kept.contains(rows_[last].key))
            continue;
        int first = last;
        while (first > 0 && !kept.contains(rows_[first - 1].key))
            --first;
        beginRemoveRows({}, first, last);
        rows_.remove(first, last - first + 1);
        endRemoveRows();
        last = first;
    }
    QSet<QString> there;
    for (const Row &row : std::as_const(rows_))
        there.insert(row.key);
    for (int i = 0; i < rows.size(); ++i) {
        if (!there.contains(rows[i].key)) {
            int last = i;
            while (last + 1 < rows.size() && !there.contains(rows[last + 1].key))
                ++last;
            beginInsertRows({}, i, last);
            for (int at = i; at <= last; ++at)
                rows_.insert(at, rows[at]);
            endInsertRows();
            i = last;
            continue;
        }
        // Every row before this one is in its place already.
        if (rows_[i].key != rows[i].key) {
            int from = i + 1;
            while (rows_[from].key != rows[i].key)
                ++from;
            beginMoveRows({}, from, from, {}, i);
            rows_.move(from, i);
            endMoveRows();
        }
        QList<int> changed;
        for (int value = 0; value < rows[i].values.size(); ++value)
            if (rows_[i].values.value(value) != rows[i].values[value])
                changed.append(Qt::UserRole + value);
        if (!changed.isEmpty()) {
            rows_[i].values = rows[i].values;
            Q_EMIT dataChanged(index(i), index(i), changed);
        }
    }
}
