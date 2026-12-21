// Виртуальная клавиатура для ручного smoke-теста: выделяет всё (Ctrl+A)
// и умеет переключать русскую группу/Alt. Нужна только для изолированного
// вложенного Hyprland, не для рабочей сессии.
#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include <wayland-client.h>
#include <xkbcommon/xkbcommon.h>
#include "virtual-keyboard.h"

static struct wl_seat *seat;
static struct zwp_virtual_keyboard_manager_v1 *manager;

static void global(void *data, struct wl_registry *registry, uint32_t name,
                   const char *iface, uint32_t version) {
    if (!strcmp(iface, "wl_seat"))
        seat = wl_registry_bind(registry, name, &wl_seat_interface, 1);
    if (!strcmp(iface, "zwp_virtual_keyboard_manager_v1"))
        manager = wl_registry_bind(
            registry, name, &zwp_virtual_keyboard_manager_v1_interface, 1);
}
static void removed(void *data, struct wl_registry *registry, uint32_t name) {}
static const struct wl_registry_listener listener = {global, removed};

int main(void) {
    struct wl_display *display = wl_display_connect(NULL);
    if (!display)
        return 1;
    struct wl_registry *registry = wl_display_get_registry(display);
    wl_registry_add_listener(registry, &listener, NULL);
    wl_display_roundtrip(display);
    if (!seat || !manager)
        return 2;

    struct zwp_virtual_keyboard_v1 *keyboard =
        zwp_virtual_keyboard_manager_v1_create_virtual_keyboard(manager, seat);
    struct xkb_context *context = xkb_context_new(XKB_CONTEXT_NO_FLAGS);
    struct xkb_rule_names names = {.layout = "us,ru"};
    struct xkb_keymap *map =
        xkb_keymap_new_from_names(context, &names, XKB_KEYMAP_COMPILE_NO_FLAGS);
    char *text = xkb_keymap_get_as_string(map, XKB_KEYMAP_FORMAT_TEXT_V1);
    int fd = memfd_create("puptr-test-map", 0);
    write(fd, text, strlen(text) + 1);
    zwp_virtual_keyboard_v1_keymap(
        keyboard, WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1, fd, strlen(text) + 1);
    wl_display_roundtrip(display);
    close(fd);
    free(text);

    puts("ready");
    fflush(stdout);
    char command[64];
    while (fgets(command, sizeof(command), stdin)) {
        if (!strncmp(command, "select", 6)) {
            zwp_virtual_keyboard_v1_modifiers(keyboard, 4, 0, 0, 0);
            zwp_virtual_keyboard_v1_key(keyboard, 0, 30, 1);
            zwp_virtual_keyboard_v1_key(keyboard, 0, 30, 0);
            zwp_virtual_keyboard_v1_modifiers(keyboard, 0, 0, 0, 0);
        } else if (!strncmp(command, "ru-alt", 6)) {
            zwp_virtual_keyboard_v1_modifiers(keyboard, 8, 0, 0, 1);
        } else if (!strncmp(command, "ru", 2)) {
            zwp_virtual_keyboard_v1_modifiers(keyboard, 0, 0, 0, 1);
        } else if (!strncmp(command, "alt", 3)) {
            zwp_virtual_keyboard_v1_modifiers(keyboard, 8, 0, 0, 0);
        } else {
            break;
        }
        wl_display_roundtrip(display);
        puts("done");
        fflush(stdout);
    }
    zwp_virtual_keyboard_v1_destroy(keyboard);
    wl_display_roundtrip(display);
    wl_display_disconnect(display);
    return 0;
}
