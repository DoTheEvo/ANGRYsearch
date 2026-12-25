#pragma once

#include <QByteArray>
#include <QLocalServer>

// Lets a second start show the window of the first one instead of its own.
class Single : public QObject {
    Q_OBJECT

public:
    // Whether a window is open already, which was then asked to come forward.
    // `token` is the permission to do so, as Wayland desktops hand out.
    bool handOver(const QByteArray &token);
    // Report other starts from now on, including those waiting for an answer.
    void listen();
    // They open a window of their own again.
    void stop() { server.close(); }

signals:
    void startedAgain(const QByteArray &token);

private:
    void answer();

    QLocalServer server;
};
