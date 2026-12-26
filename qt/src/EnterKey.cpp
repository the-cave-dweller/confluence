// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "EnterKey.h"

#include "Settings.h"

#include <QCoreApplication>
#include <QInputMethodEvent>
#include <QKeyEvent>

static QPointer<Settings> theSettings;

void EnterKey::setSettings(Settings *settings)
{
    theSettings = settings;
}

bool EnterKey::sends(const QString &choice, bool wide, Qt::KeyboardModifiers held)
{
    // Whatever was chosen, there is a key for each.
    if (held & Qt::ControlModifier)
        return true;
    if (held & Qt::ShiftModifier)
        return false;
    return choice == QLatin1String("on") || (choice != QLatin1String("off") && wide);
}

bool EnterKey::leavesUp(Qt::KeyboardModifiers held, const QString &written)
{
    return written.isEmpty() && !(held & (Qt::ControlModifier | Qt::ShiftModifier | Qt::AltModifier | Qt::MetaModifier));
}

EnterKey::EnterKey(QObject *parent)
    : QObject(parent)
{
    if (!theSettings)
        return;
    connect(theSettings, &Settings::changed, this, &EnterKey::ask);
    ask();
}

void EnterKey::ask()
{
    if (const QString choice = theSettings->value(QStringLiteral("composer.enter_sends")).toString(); !choice.isEmpty())
        choice_ = choice;
}

void EnterKey::setField(QObject *field)
{
    if (field == field_)
        return;
    if (field_)
        field_->removeEventFilter(this);
    field_ = field;
    if (field_)
        field_->installEventFilter(this);
    Q_EMIT changed();
}

bool EnterKey::eventFilter(QObject *object, QEvent *event)
{
    if (object != field_)
        return false;
    if (event->type() == QEvent::KeyPress) {
        const auto *key = static_cast<QKeyEvent *>(event);
        if (key->key() == Qt::Key_Up && leavesUp(key->modifiers(), field_->property("text").toString() + field_->property("preeditText").toString())) {
            event->accept();
            Q_EMIT wentUp();
            return true;
        }
        if ((key->key() != Qt::Key_Return && key->key() != Qt::Key_Enter) || !sends(choice_, wide_, key->modifiers()))
            return false;
        event->accept();
        Q_EMIT sent();
        return true;
    }
    if (event->type() == QEvent::InputMethod) {
        const auto *input = static_cast<QInputMethodEvent *>(event);
        QString written = input->commitString();
        // More lines than one are a text that was put in.
        if (!written.endsWith(QLatin1Char('\n')) || written.count(QLatin1Char('\n')) > 1 || !sends(choice_, wide_, Qt::NoModifier))
            return false;
        written.chop(1);
        QInputMethodEvent rest(input->preeditString(), input->attributes());
        rest.setCommitString(written, input->replacementStart(), input->replacementLength());
        QCoreApplication::sendEvent(object, &rest);
        event->accept();
        Q_EMIT sent();
        return true;
    }
    return false;
}
