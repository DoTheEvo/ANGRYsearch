#pragma once

#include <QColor>
#include <QIcon>
#include <QString>

enum class Glyph {
    // Kinds of files, as solid shapes that tell apart at a glance.
    Folder, Video, Audio, Image, Text, Sheet, Archive, Disc, Code, Program, File,
    // For buttons, as lines.
    Search, Prompt, Refresh, Gear
};

// Drawn here, sharp at any size, as many systems have no icons for these.
QIcon glyph(Glyph, const QColor &);

// Judges by the name alone. The file is never opened, as its drive may hang.
QIcon iconFor(const QString &name, bool isDir);

enum class IconColors { Usual, MonokaiDark, MonokaiLight };
void useIconColors(IconColors);
