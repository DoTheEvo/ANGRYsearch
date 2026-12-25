#include "single.h"
#include "window.h"

#include <QApplication>
#include <QMessageBox>
#include <cstdio>
#include <cstring>

int main(int argc, char **argv) {
    // Before anything else, so that no window opens.
    if (argc > 1) {
        const bool version = !std::strcmp(argv[1], "--version") || !std::strcmp(argv[1], "-V");
        const bool help = !std::strcmp(argv[1], "--help") || !std::strcmp(argv[1], "-h");
        if (version)
            std::puts("angrysearch " ANGRY_VERSION);
        else
            std::fputs("usage: angrysearch [--version]\n", help ? stdout : stderr);
        return version || help ? 0 : 2;
    }
    // Qt takes it out of the environment.
    const QByteArray token = qgetenv("XDG_ACTIVATION_TOKEN");
    QApplication app(argc, argv);
    QApplication::setApplicationName(QStringLiteral("angrysearch"));
    QApplication::setApplicationDisplayName(QStringLiteral("ANGRYsearch"));
    // Lets Wayland desktops and rules tell which program the window is of.
    QGuiApplication::setDesktopFileName(QStringLiteral("angrysearch"));

    Single single;
    if (single.handOver(token))
        return 0;
    Window window;
    if (!window.error.isEmpty()) {
        single.stop();
        std::fprintf(stderr, "angrysearch: %s\n", qPrintable(window.error));
        QMessageBox::critical(nullptr, QStringLiteral("ANGRYsearch"), window.error);
        return 1;
    }
    window.show();
    QObject::connect(&single, &Single::startedAgain, &window, &Window::comeForward);
    single.listen();
    return QApplication::exec();
}
