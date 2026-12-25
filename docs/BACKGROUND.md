# Running in the background

`confluenced`, the service, keeps the accounts connected, stores the history and tells of new messages. The windows
of both interfaces are its clients, and it goes on without them. Two switches decide when it runs, in *Settings →
General → Background*:

| Switch | On, as it comes | Off |
|---|---|---|
| Stay connected with the window closed (*Seguir conectado con la ventana cerrada*) | The service goes on without a window | It ends about 30 seconds after the last window is closed, once what is under way has finished: a message that leaves, a call, a login. Nothing tells of new messages until a window is opened |
| Start when the session starts (*Iniciar al abrir la sesión*) | It starts when you log in | It starts when a window is opened, and then goes on until you log out |

The second one needs the first: without staying in the background there is nothing to start with the session. Both
apply at once and are kept in `~/.config/confluence/daemon.json`.

## How it starts

The package has a systemd user unit, `confluenced.service`, which starts with every graphical session, and an entry in
`/etc/xdg/autostart` for sessions without systemd. Both run

    confluenced --session

With `--session` the service looks at the two switches first. If it is not wanted it ends at once, with status 0:
systemd takes that for a success and does not start it again. `systemctl --user status confluenced.service` then says
`inactive (dead)`, which is right and not a failure.

A window that finds no service asks systemd to start the unit. If that one does not stay, because the switches say so or
because there is no systemd, the window runs `confluenced` itself, without the option. That way the switches never keep
an open window from working.

## By hand

```bash
systemctl --user start confluenced.service    # does not stay with one of the switches off
systemctl --user stop confluenced.service     # close the windows first: an open one starts it again
systemctl --user restart confluenced.service  # with one of the switches off it stops and does not come back
systemctl --user status confluenced.service
journalctl --user -u confluenced.service      # what it says
```

These reach only a service that systemd started. `confluenced` in a terminal runs it whatever the switches say, and
Ctrl+C ends it. There is one for each user: a second one ends with status 1 and says that it is already running.

## After an update

The package restarts the unit of every user who is logged in, if it is running, and starts none that is not. A service
that a window or the autostart entry started goes on with the old version until a window of the new one is opened, which
replaces it.

A restart is a start like any other for the unit: it looks at the two switches again. If you turned *Start when the
session starts* off since you logged in, the unit that was still running ends at once instead of going on until you log
out, and nothing tells of new messages until a window is opened. The same happens with a restart by hand.
