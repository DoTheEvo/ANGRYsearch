// C interface to the search engine, implemented in crates/ffi.
//
// All functions must be called from one thread. Text is not terminated, and
// what a function returns stays valid only until the next call.
#pragma once

#include <cstddef>
#include <cstdint>

extern "C" {

struct Angry;

struct AngryText {
    const char *data;
    size_t len;
};

struct AngryRow {
    AngryText path;     // any bytes, not necessarily UTF-8
    size_t name_start;  // where in the path the name begins
    AngryText size;
    AngryText date;
    AngryText exact_date;
    const size_t *marks;  // pairs of start and end in the path, to highlight
    size_t marks_len;     // twice the number of pairs
    float share;          // size compared to the biggest file found, 0 to 1
    bool is_dir;
    bool offline;
    bool locked;  // in an encrypted folder without its key
};

// Lists have one entry per line.
struct AngrySettings {
    AngryText root;
    AngryText exclude;
    AngryText network;
    AngryText file_manager;
    bool include_network;
    int32_t theme;  // as for angry_theme
    int32_t text_size;  // as for angry_text_size
    bool close_on_open;
    int32_t style;  // as for angry_style
};

// Calls notify, from any thread, whenever angry_poll has something to do.
// Returns null after calling error if the settings are broken.
Angry *angry_new(void (*notify)(void *), void *context, void (*error)(void *, AngryText));
void angry_free(Angry *);

// Returns whether the results are different ones now.
bool angry_poll(Angry *);
// Notices an index written by others. To be called every few seconds.
void angry_check_index(Angry *);

// By 0 full path, 1 name, 2 regex.
void angry_search(Angry *, AngryText text, size_t by);
// The one at the start, and the one to remember for the next.
void angry_start_by(Angry *, size_t by);
size_t angry_next_start_by(const Angry *);
// 0 all, 1 folders, 2 video, 3 audio, 4 images, 5 documents.
void angry_show_only(Angry *, size_t filter);
void angry_update(Angry *);
// Deletes the index and makes a new one.
void angry_rebuild(Angry *);
bool angry_updating(const Angry *);
// How the last update ended, while that is news: 0 not, 1 well, 2 with problems.
int32_t angry_outcome(const Angry *);
AngryText angry_outcome_text(Angry *);

// Columns are name, path, size, date. Choosing one again reverses it.
void angry_choose_column(Angry *, size_t column);
size_t angry_sorted_column(const Angry *);
bool angry_sorted_descending(const Angry *);
// The order as text, for remembering it.
AngryText angry_order(Angry *);
void angry_set_order(Angry *, AngryText);

size_t angry_count(const Angry *);
bool angry_row(Angry *, size_t row, AngryRow *);
// The row showing a path, or -1.
int64_t angry_find(const Angry *, AngryText path, bool is_dir);
// Reads size and date of these rows from the disk.
void angry_refresh(Angry *, size_t first, size_t count);

void angry_open(const Angry *, AngryText path);
// Whether the window should close, because a file or folder was opened from it.
bool angry_closing(const Angry *);
void angry_open_folder(const Angry *, AngryText path);

AngryText angry_status(Angry *);
// How old the index is. Empty during an update.
AngryText angry_index_age(Angry *);
// Drives whose files cannot be opened, mostly empty.
AngryText angry_offline(Angry *);
// To be shown quietly beside the status for a moment, mostly empty.
AngryText angry_notice(Angry *);
AngryText angry_index_status(Angry *);
// 0 ember, 1 soft, 2 terminal, 3 monokai.
int32_t angry_style(const Angry *);
// 0 for the desktop's, 1 dark, 2 light.
int32_t angry_theme(const Angry *);
// In points, 0 for the desktop's.
int32_t angry_text_size(const Angry *);

// Both return what went wrong, or empty. Reading always fills in the settings,
// if need be with those in use.
AngryText angry_settings(Angry *, AngrySettings *);
AngryText angry_save_settings(Angry *, const AngrySettings *);
AngryText angry_settings_path(Angry *);
void angry_edit_settings(Angry *);
// The network drives mounted now, one per line.
AngryText angry_network_drives(Angry *);
// 1 if hourly updates are on, 0 if off, -1 if not available or not known yet.
int32_t angry_hourly(const Angry *);
void angry_set_hourly(Angry *, bool);
// Looks again whether and when they run. The answer comes with angry_poll.
void angry_check_timer(const Angry *);
// Some lines on that, to show.
AngryText angry_timer_status(Angry *);

AngryText angry_state_path(Angry *, AngryText name);
}
