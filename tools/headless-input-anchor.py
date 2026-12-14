#!/usr/bin/env python3
"""Hold one virtual pointer and keyboard on a headless Wayland seat until killed.

wlrctl and wtype create and destroy a virtual device per invocation. On a seat
with no other device that toggles the seat's capability, and a client
re-binding wl_pointer or wl_keyboard loses the events that follow. Keeping one
device of each kind alive pins the capabilities, so short-lived tools deliver
every event. Speaks the Wayland wire protocol directly; needs WAYLAND_DISPLAY
and, for the keyboard, an XKB keymap file as the first argument.
"""
import os
import socket
import struct
import sys


def message(object_id, opcode, payload=b""):
    size = 8 + len(payload)
    return struct.pack("<IHH", object_id, opcode, size) + payload


def string_arg(text):
    data = text.encode() + b"\0"
    padded = data + b"\0" * ((4 - len(data) % 4) % 4)
    return struct.pack("<I", len(data)) + padded


def main():
    runtime = os.environ["XDG_RUNTIME_DIR"]
    display = os.environ.get("WAYLAND_DISPLAY", "wayland-0")
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.connect(display if display.startswith("/") else os.path.join(runtime, display))

    registry_id, sync_id = 2, 3
    sock.sendall(message(1, 1, struct.pack("<I", registry_id)))  # wl_display.get_registry
    sock.sendall(message(1, 0, struct.pack("<I", sync_id)))  # wl_display.sync

    globals_ = {}
    buffer = b""
    synced = False
    while not synced:
        chunk = sock.recv(65536)
        if not chunk:
            sys.exit("compositor closed the connection")
        buffer += chunk
        while len(buffer) >= 8:
            object_id, opcode, size = struct.unpack_from("<IHH", buffer)
            if len(buffer) < size:
                break
            body, buffer = buffer[8:size], buffer[size:]
            if object_id == registry_id and opcode == 0:  # wl_registry.global
                name, length = struct.unpack_from("<II", body)
                interface = body[8 : 8 + length - 1].decode()
                offset = 8 + length + ((4 - length % 4) % 4)
                (version,) = struct.unpack_from("<I", body, offset)
                globals_[interface] = (name, version)
            elif object_id == sync_id:
                synced = True

    for needed in ("wl_seat", "zwlr_virtual_pointer_manager_v1"):
        if needed not in globals_:
            sys.exit(f"compositor lacks {needed}")

    def bind(new_id, interface, version):
        name, _ = globals_[interface]
        payload = struct.pack("<I", name) + string_arg(interface) + struct.pack("<II", version, new_id)
        sock.sendall(message(registry_id, 0, payload))

    seat_id, manager_id, pointer_id = 4, 5, 6
    bind(seat_id, "wl_seat", 1)
    bind(manager_id, "zwlr_virtual_pointer_manager_v1", 1)
    # create_virtual_pointer(seat, new_id)
    sock.sendall(message(manager_id, 0, struct.pack("<II", seat_id, pointer_id)))
    print("virtual pointer anchored", flush=True)

    keymap = sys.argv[1] if len(sys.argv) > 1 else None
    if keymap and "zwp_virtual_keyboard_manager_v1" in globals_:
        keyboard_manager_id, keyboard_id = 7, 8
        bind(keyboard_manager_id, "zwp_virtual_keyboard_manager_v1", 1)
        # create_virtual_keyboard(seat, new_id)
        sock.sendall(message(keyboard_manager_id, 0, struct.pack("<II", seat_id, keyboard_id)))
        with open(keymap, "rb") as source:
            size = os.fstat(source.fileno()).st_size
            # keymap(format = xkb_v1, fd, size); the fd travels as ancillary data
            sock.sendmsg(
                [message(keyboard_id, 0, struct.pack("<II", 1, size))],
                [(socket.SOL_SOCKET, socket.SCM_RIGHTS, struct.pack("i", source.fileno()))],
            )
        print("virtual keyboard anchored", flush=True)
    ready_id = 9
    sock.sendall(message(1, 0, struct.pack("<I", ready_id)))  # wl_display.sync
    buffer = b""
    ready = False
    while True:
        chunk = sock.recv(65536)
        if not chunk:
            break
        if ready:
            continue
        buffer += chunk
        while len(buffer) >= 8:
            object_id, _opcode, size = struct.unpack_from("<IHH", buffer)
            if len(buffer) < size:
                break
            buffer = buffer[size:]
            if object_id == ready_id:
                # The compositor has processed every request above.
                print("ready", flush=True)
                ready = True
                break


if __name__ == "__main__":
    main()
