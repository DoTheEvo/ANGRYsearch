#include "single.h"

#include <QGuiApplication>
#include <QLocalSocket>
#include <QStandardPaths>

// Each desktop has its own window, as another one could not show it.
static QString address() {
    const QString platform = QGuiApplication::platformName();
    const char *variable = platform.startsWith(QLatin1String("wayland")) ? "WAYLAND_DISPLAY" : "DISPLAY";
    QString name = QStringLiteral("angrysearch-") + platform + '-' + qEnvironmentVariable(variable);
    // Only this user can get into the folder.
    return QStandardPaths::writableLocation(QStandardPaths::RuntimeLocation) + '/' + name.replace('/', '_');
}

bool Single::handOver(const QByteArray &token) {
    const QString name = address();
    // Twice, as the other one may be closing just now.
    for (int attempt = 0; attempt < 2; ++attempt) {
        QLocalSocket socket;
        socket.connectToServer(name);
        if (socket.waitForConnected(500)) {
            socket.write(token + '\n');
            // A window that hangs is no use, so do not wait for long.
            if (socket.waitForReadyRead(2000))
                return true;
            if (socket.state() == QLocalSocket::ConnectedState)
                return false;
        }
        // Left behind by a crash.
        QLocalServer::removeServer(name);
        server.setSocketOptions(QLocalServer::UserAccessOption);
        if (server.listen(name))
            return false;
    }
    return false;
}

void Single::listen() {
    connect(&server, &QLocalServer::newConnection, this, &Single::answer);
    answer();
}

void Single::answer() {
    while (QLocalSocket *socket = server.nextPendingConnection()) {
        connect(socket, &QLocalSocket::disconnected, socket, &QObject::deleteLater);
        const auto read = [this, socket] {
            if (!socket->canReadLine())
                return;
            const QByteArray token = socket->readLine().trimmed();
            socket->write("ok\n");
            socket->flush();
            emit startedAgain(token);
        };
        connect(socket, &QLocalSocket::readyRead, this, read);
        read();
    }
}
