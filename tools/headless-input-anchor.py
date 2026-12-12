#!/usr/bin/env python3
"""Hold one virtual pointer on a headless Wayland seat until killed.

wlrctl creates and destroys a virtual pointer per invocation. On a seat with
no other pointer that toggles the seat's pointer capability, and a client
re-binding wl_pointer loses the button event that follows. Keeping one device
alive pins the capability, so short-lived wlrctl calls deliver every event.
Speaks the Wayland wire protocol directly; needs only WAYLAND_DISPLAY.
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
    sock.sendall(message(1, 0, struct.pack("<I", 7)))
    print("virtual pointer anchored", flush=True)
    while sock.recv(65536):
        pass


if __name__ == "__main__":
    main()
