// The styles, and their colors, which are all derived from the palette. So
// every style works with the desktop's colors too.
#pragma once

#include <QColor>
#include <QObject>
#include <QString>

struct Look {
    // Numbered as for angry_style.
    enum Style { Ember, Soft, Terminal, Monokai };

    Style style;
    QColor base, text, muted, faint, line, edge, hover, tint, accent, onAccent;
    // The selected row and what is written on it.
    QColor selected, onSelected, onSelectedMuted;
    // Matches: color of the letters and of what is behind them, if any.
    QColor mark, markBack;
    // Sizes, and the bars comparing them.
    QColor number, bar;
    // Behind the icons of files, if any.
    QColor tile;
    int radius;
    // Added to the height of the text.
    int rowSpace;
    bool dark;

    static Look now();
    QString styleSheet() const;
};

// Style and theme as for angry_style and angry_theme, text size in points or 0
// for the desktop's.
void applyLook(int style, int theme, int textSize);

// Windows with a style sheet have to drop it before a change, or they would
// not take on a new font, and make a new one after it.
class LookChange : public QObject {
    Q_OBJECT

public:
    static LookChange *instance();

signals:
    void begins();
    void done();
};
