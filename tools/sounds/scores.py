"""The scores of the shipped sound packs.

Shared grammar, so a listener who learned one pack understands the next:
rising is arrival or success, falling is departure, a repeated pitch asks for
attention, a tight low interval is an error. Each pack writes its own motifs
and plays them on its own instruments.
"""

import synth
from synth import hz, noise, notes, pulse, sweep

# Momentary loudness (LUFS) by how much a cue may ask of the listener. All
# packs share it, so switching packs does not change how loud the desktop is.
LOUDNESS = {
    "alert": -18.0,
    "session": -21.0,
    "notice": -21.0,
    "status": -24.0,
    "touch": -30.0,
}


class Theme:
    def __init__(self, play, finish, cues):
        self.play = play
        self.finish = finish
        self.cues = {}
        for name, (kind, score) in cues.items():
            self.cues[name] = (kind, self.player(score))

    def player(self, score):
        parts = score if isinstance(score, list) else [score]

        def play(mix):
            for part in parts:
                if callable(part):
                    part(mix)
                else:
                    for note in notes(part):
                        self.play(mix, *note)
        return play


def hit(seconds, center, width=0.6, at=0.0, level=1.0, curve=3.0, pan=0.0, attack=0.001):
    """A noise burst as a score part."""
    return lambda mix: mix.add(
        at, [level * v for v in noise(mix.random, seconds, center, width, attack, curve)], pan)


def voice(samples, at=0.0, level=1.0, pan=0.0):
    """Any rendered voice as a score part; `samples` is called when played."""
    return lambda mix: mix.add(at, [level * value for value in samples()], pan)


# --- calm: felt-soft mallets in a small warm room, D major pentatonic ---------

def calm_note(mix, pitch, start, velocity, decay, pan):
    body = synth.modal(pitch, [
        (1, velocity, 0.75 * decay), (2, 0.22 * velocity, 0.42 * decay),
        (3.01, 0.07 * velocity ** 2, 0.2 * decay), (0.5, 0.12 * velocity, 0.5 * decay),
    ], attack=0.007)
    mix.add(start, synth.lowpass(body, 4200), pan)
    mix.add(start, [0.05 * velocity * v for v in noise(mix.random, 0.03, 1400, 0.8, 0.003)], pan)


def calm_pad(score, seconds, attack, release, level=0.16):
    def play(mix):
        for pitch, start, velocity, _, pan in notes(score):
            samples = synth.pad(pitch, seconds, attack, release)
            mix.add(start, [level * velocity * value for value in samples], pan)
    return play


CALM = Theme(calm_note, lambda mix: synth.room(mix, 0.22, 0.7, 0.55, 0.45), {
    "notification": ("notice", "A4@0:.8|-.2 D5@.11|.2"),
    "notification-low": ("status", "D5:.6"),
    "notification-critical": ("alert", "D5|-.2 D5@.16|.2 F#5@.32:1~1.2"),
    "message-new-instant": ("notice", "D5:.8|-.2 F#5@.08:.9|.1 A5@.16:.7|.2"),
    "message-new-email": ("notice", "A4:.8|-.2 B4@.1:.8 E5@.22:1~1.3|.2"),
    "phone-incoming-call": ("alert", "D5|-.2 A5@.14|.2 F#5@.28 D5@.7|-.2 A5@.84|.2 F#5@.98~1.4"),
    "complete": ("notice", "D5:.8|-.2 A5@.1:.9~1.3|.2 D4@.1:.5"),
    "alarm-clock-elapsed": ("alert", "A5|-.2 F#5@.14|.2 A5@.28 A5@.72|-.2 F#5@.86|.2 A5@1.0~1.4"),
    "audio-volume-change": ("touch", "D5:.8~.35"),
    "screen-capture": ("status", [hit(.045, 2600, .7), hit(.06, 1500, .7, .07, .8), "A5@.07:.25~.4"]),
    "screen-recording-start": ("status", "D5:.8~.6 A5@.1:.8~.8"),
    "screen-recording-stop": ("status", "A5:.8~.6 D5@.1:.8~.8"),
    "device-added": ("status", "E5:.8~.6|-.2 A5@.09:.9~.9|.2"),
    "device-removed": ("status", "A5:.8~.6|.2 E5@.09:.8~.9|-.2"),
    "network-connectivity-established": ("status", "A4:.7~.6 D5@.08:.8~.6 E5@.16:.8~.9"),
    "network-connectivity-lost": ("status", "E5:.7~.6 D5@.08:.8~.6 A4@.16:.8~.9"),
    "battery-low": ("notice", "F#5:.9 D5@.16:.9 B4@.32:.9~1.2"),
    "battery-caution": ("alert", "F#5 D5@.13 B4@.26 F#5@.6 D5@.73 B4@.86~1.3"),
    "power-plug": ("status", "D4:.9 A4@.07:.9 D5@.14:.9"),
    "power-unplug": ("status", "D5:.8 A4@.07:.9 D4@.14:.9"),
    "desktop-login": ("session", [calm_pad("D4|-.5 A4|.4 E5:.6", 1.9, .35, 1.1),
                                  "D5@.1:.7|-.3 E5@.26:.7 A5@.42:.8|.2 F#5@.66:.8~1.8|.3"]),
    "desktop-logout": ("session", [calm_pad("D4|-.4 F#4:.8|.4", 1.4, .15, 1.0),
                                   "A5:.7|.2 F#5@.16:.7 D5@.32:.8~1.6|-.2"]),
    "desktop-screen-lock": ("status", "A4:.9~.6 D4@.09:1~.8"),
    "desktop-screen-unlock": ("status", "D4:.9~.6 A4@.09:1~.7 D5@.18:.7~.9"),
    "authentication-error": ("notice", "Bb3:1~.7 A3@.14:1~.9"),
    "dialog-information": ("notice", "F#5:.8 A5@.1:.7~1.1"),
    "dialog-question": ("notice", "D5:.8 E5@.12:.8 B5@.24:.7~1.1"),
    "dialog-warning": ("notice", "F#4 A4:.8 F#4@.2 A4@.2:.8~1.2"),
    "dialog-error": ("alert", "E4 Bb3 E4@.18~1.1 Bb3@.18~1.2"),
    "bell": ("notice", "A5:.8~1.1"),
    "window-new": ("touch", "A4:.6~.4 D5@.05:.6~.4"),
    "window-close": ("touch", "D5:.6~.4 A4@.05:.6~.4"),
    "menu-popup": ("touch", "E5:.5~.25"),
    "button-pressed": ("touch", [hit(.02, 1800, .8), "D5:.3~.15"]),
})


# --- glass: rung crystal and water drops, long bright air, E lydian -----------

def glass_note(mix, pitch, start, velocity, decay, pan):
    mix.add(start, synth.modal(pitch, [
        (1, .8 * velocity, 1.3 * decay), (2.32, .34 * velocity, .8 * decay),
        (4.25, .2 * velocity, .45 * decay), (6.63, .11 * velocity, .25 * decay),
        (9.38, .05 * velocity, .12 * decay),
    ], attack=0.0025, detune=0.0011), pan)


def drop(low, high, at=0.0, level=0.8, pan=0.0, seconds=0.11):
    return voice(lambda: sweep(low, high, seconds, .004, ((1, 1), (2, .12))), at, level, pan)


GLASS = Theme(glass_note, lambda mix: synth.room(mix, 0.42, 1.3, 0.18, 0.8), {
    "notification": ("notice", "B5:.7|-.4 F#6@.075:.9|.4"),
    "notification-low": ("status", [drop(900, 1500), "F#6@.05:.3~.6"]),
    "notification-critical": ("alert", "E6|-.4 A#5|.4 E6@.17|.4 A#5@.17|-.4 E6@.34~1.2"),
    "message-new-instant": ("notice", [drop(700, 1300, 0, .5, -.4), "G#5@.06:.7|-.2 B5@.13:.8 E6@.2:.8|.4"]),
    "message-new-email": ("notice", "E5:.6|-.4 B5@.09:.7 D#6@.2:.9~1.2|.4"),
    "phone-incoming-call": ("alert", "E6|-.4 B5@.11|.4 F#6@.22 E6@.66|-.4 B5@.77|.4 F#6@.88~1.3"),
    "complete": ("notice", "E5:.6|-.3 B5@.06:.7 E6@.12:.8|.3 G#6@.18:.6~1.2"),
    "alarm-clock-elapsed": ("alert", "F#6|-.4 B5@.1|.4 F#6@.2|-.4 B5@.3|.4 F#6@.75|-.4 B5@.85|.4 F#6@.95~1.3"),
    "audio-volume-change": ("touch", [drop(1100, 1600, 0, 1, 0, .06)]),
    "screen-capture": ("status", [hit(.05, 5200, .5), hit(.05, 3400, .5, .06, .8), "B6@.06:.25~.5"]),
    "screen-recording-start": ("status", "B5:.6~.6|-.3 E6@.1:.7~.8|.3"),
    "screen-recording-stop": ("status", "E6:.6~.6|.3 B5@.1:.7~.8|-.3"),
    "device-added": ("status", [drop(600, 1200, 0, .7, -.3), "E6@.08:.7~.8|.3"]),
    "device-removed": ("status", [drop(1200, 600, .08, .7, -.3), "E6:.6~.6|.3"]),
    "network-connectivity-established": ("status", "E5:.5~.5|-.4 A#5@.06:.6~.5 E6@.12:.7~.8|.4"),
    "network-connectivity-lost": ("status", "E6:.6~.5|.4 A#5@.06:.6~.5 E5@.12:.6~.8|-.4"),
    "battery-low": ("notice", "D#6:.8|.3 B5@.15:.8 G#5@.3:.9|-.3"),
    "battery-caution": ("alert", "D#6|.3 B5@.12 G#5@.24|-.3 D#6@.55|.3 B5@.67 G#5@.79~1.2|-.3"),
    "power-plug": ("status", [drop(400, 1600, 0, .6, 0, .2), "B5@.14:.7~.8"]),
    "power-unplug": ("status", [drop(1600, 400, .04, .6, 0, .2), "B5:.6~.6"]),
    "desktop-login": ("session", [calm_pad("E4:.8|-.6 B4:.8|.6 F#5:.5", 2.0, .5, 1.2, .2),
                                  "E5:.5|-.5 B5@.12:.6|-.2 F#6@.24:.7|.2 G#6@.38:.6|.5 B6@.54:.5~1.4"]),
    "desktop-logout": ("session", [calm_pad("E4:.8|-.6 G#4:.8|.6", 1.5, .2, 1.1, .2),
                                   "B6:.4|.4 G#6@.12:.5|.1 E6@.24:.6|-.1 B5@.38:.7~1.3|-.4"]),
    "desktop-screen-lock": ("status", [hit(.03, 3000, .5), "B5@.02:.7~.5 E5@.1:.8~.7"]),
    "desktop-screen-unlock": ("status", [hit(.03, 3000, .5), "E5@.02:.6~.5 B5@.1:.7~.5 E6@.18:.6~.8"]),
    "authentication-error": ("notice", "D5:1~.5 C#5:.8~.5 D5@.15:1~.6 C#5@.15:.8~.6"),
    "dialog-information": ("notice", "G#5:.7|-.3 E6@.1:.7|.3"),
    "dialog-question": ("notice", "B5:.7|-.3 A#5@.12:.7 F#6@.24:.7|.3"),
    "dialog-warning": ("notice", "B5:.8|-.3 A5:.5|.3 B5@.2:.8|.3 A5@.2:.5|-.3"),
    "dialog-error": ("alert", "E5|-.3 A#4|.3 F5@.02:.6 E5@.2|.3 A#4@.2|-.3 F5@.22:.6"),
    "bell": ("notice", "E6:.8~1.2"),
    "window-new": ("touch", [drop(700, 1500, 0, .8, 0, .09)]),
    "window-close": ("touch", [drop(1500, 700, 0, .8, 0, .09)]),
    "menu-popup": ("touch", [drop(1400, 1900, 0, .8, 0, .04)]),
    "button-pressed": ("touch", [hit(.012, 4500, .6), drop(1800, 1700, 0, .4, 0, .03)]),
})


# --- terminal: a CRT's speaker, relays and a line printer ----------------------

def terminal_note(mix, pitch, start, velocity, decay, pan):
    beep = pulse([pitch], .085 * decay, .5, .0015, .012)
    mix.add(start, [.5 * velocity * value for value in synth.lowpass(synth.lowpass(beep, 3600), 5200)], pan * .3)


def relay(at=0.0, level=1.0):
    def play(mix):
        for offset, center, gain in ((0, 1900, 1), (.004, 3300, .7), (.013, 900, .5)):
            mix.add(at + offset, [level * gain * v for v in noise(mix.random, .018, center, .35, .0005, 4)])
    return play


def chatter(at, count, spacing=0.022, level=0.6):
    def play(mix):
        for index in range(count):
            start = at + spacing * index + mix.random.uniform(0, .004)
            mix.add(start, [level * v for v in noise(mix.random, .014, 2400 + 300 * (index % 3), .4, .0005, 4)])
    return play


def hum(seconds, level=0.05, at=0.0):
    return voice(lambda: synth.pad(120, seconds, .05, .3, 2), at, level)


TERMINAL = Theme(terminal_note, lambda mix: synth.room(mix, 0.1, 0.22, 0.6, 0.15), {
    "notification": ("notice", "E5~1 B5@.1~1.6"),
    "notification-low": ("status", "E5:.8~.7"),
    "notification-critical": ("alert", "B5~1 E5@.1~1 B5@.2~1 E5@.3~1 B5@.4~2"),
    "message-new-instant": ("notice", [chatter(0, 4), "B5@.1~1 E6@.2~1.2"]),
    "message-new-email": ("notice", [chatter(0, 9), "E5@.22~1 G#5@.31~1 B5@.4~1.6"]),
    "phone-incoming-call": ("alert", " ".join(
        f"{pitch}@{start + .05 * step:.2f}~.6" for start in (0, .6)
        for step, pitch in enumerate(("A5", "E6") * 4))),
    "complete": ("notice", [chatter(0, 5), "E5@.13~.8 E6@.21~1.8"]),
    "alarm-clock-elapsed": ("alert", " ".join(
        f"B5@{start + .11 * step:.2f}~.7" for start in (0, .55, 1.1) for step in range(3))),
    "audio-volume-change": ("touch", "B4:.8~.25"),
    "screen-capture": ("status", [relay(), relay(.07), chatter(.1, 5, .018, .4)]),
    "screen-recording-start": ("status", [relay(), "E5@.05~1.2"]),
    "screen-recording-stop": ("status", ["E5~1.2", relay(.13)]),
    "device-added": ("status", [relay(), "E5@.05~.7 A5@.12~1"]),
    "device-removed": ("status", ["A5~.7 E5@.07~1", relay(.17)]),
    "network-connectivity-established": ("status", "E5~.5 F#5@.05~.5 A5@.1~.5 B5@.15~1.2"),
    "network-connectivity-lost": ("status", "B5~.5 A5@.05~.5 F#5@.1~.5 E5@.15~1.2"),
    "battery-low": ("notice", "A4~1.6 A4@.22~1.6"),
    "battery-caution": ("alert", "A4~1.4 F4@.14~1.4 A4@.42~1.4 F4@.56~1.4 A4@.84~1.4 F4@.98~2"),
    "power-plug": ("status", [relay(), hum(.5, .3, .02), "E4@.06~.9 E5@.15~1"]),
    "power-unplug": ("status", ["E5~.7 E4@.08~1.2", relay(.2)]),
    "desktop-login": ("session", [relay(), hum(1.3, .22, .03), chatter(.18, 14, .024, .45),
                                  "E4@.58~.9 B4@.67~.9 E5@.76~.9 G#5@.85~.9 B5@.94~3"]),
    "desktop-logout": ("session", ["B5~.9 E5@.09~.9 E4@.18~2", relay(.42),
                                   voice(lambda: sweep(900, 60, .5, .004), .44, .4)]),
    "desktop-screen-lock": ("status", [relay(), "E5@.04~.6 B4@.11~1", relay(.21, .7)]),
    "desktop-screen-unlock": ("status", [relay(), "B4@.04~.6 E5@.11~1"]),
    "authentication-error": ("notice", "E3~1.6 E3@.2~2.4"),
    "dialog-information": ("notice", "B5~.8 B5@.1~.8"),
    "dialog-question": ("notice", "E5~.8 G#5@.09~.8 D6@.18~1.4"),
    "dialog-warning": ("notice", "A4~1.2 A4@.15~1.2 A4@.3~1.2"),
    "dialog-error": ("alert", "E3~3.2 F3~3.2"),
    "bell": ("notice", "A5~2"),
    "window-new": ("touch", [relay(0, .7)]),
    "window-close": ("touch", [relay(0, .7), relay(.03, .4)]),
    "menu-popup": ("touch", [chatter(0, 2, .02, 1)]),
    "button-pressed": ("touch", [chatter(0, 1, .02, 1)]),
})


# --- millennium: electric piano, glockenspiel and airy strings, F add9 --------

def millennium_note(mix, pitch, start, velocity, decay, pan):
    mix.add(start, [.6 * velocity * v for v in synth.fm(pitch, 1, 1.5 * velocity, 1.2 * decay, .5, .003)], pan)
    mix.add(start, [.22 * velocity * v for v in synth.fm(pitch * 2, 3.5, .8, .5 * decay, .12, .002)], -pan)


MILLENNIUM = Theme(millennium_note, lambda mix: synth.room(mix, 0.3, 1.0, 0.35, 0.6), {
    "notification": ("notice", "C6:.7|-.3 A5@.09:.7 D6@.18:.9|.3"),
    "notification-low": ("status", "A5:.6~.7"),
    "notification-critical": ("alert", "D6 G#5:.7 D6@.17 G#5@.17:.7 D6@.34~1.1 F5@.34:.7"),
    "message-new-instant": ("notice", [drop(500, 900, 0, .5), "G5@.06:.8|-.2 D6@.14:.8|.2"]),
    "message-new-email": ("notice", "F5:.6|-.3 C6@.08:.7 E6@.16:.7|.3 G6@.27:.7~1.2"),
    "phone-incoming-call": ("alert", "A5 C6@.1 G5@.2 C6@.3 A5@.75 C6@.85 G5@.95 C6@1.05~1.2"),
    "complete": ("notice", "F5:.7|-.3 A5@.07:.7 G5@.14:.7 C6@.24:.9~1.2|.3 F4@.24:.5"),
    "alarm-clock-elapsed": ("alert", "G6 E6@.1 G6@.2 E6@.3 G6@.8 E6@.9 G6@1.0 E6@1.1~1.2"),
    "audio-volume-change": ("touch", "A5:.7~.2"),
    "screen-capture": ("status", [hit(.04, 3200, .6), hit(.06, 1900, .6, .075, .9), hit(.09, 900, .8, .1, .3)]),
    "screen-recording-start": ("status", "F5:.7~.5 C6@.1:.7~.7"),
    "screen-recording-stop": ("status", "C6:.7~.5 F5@.1:.7~.7"),
    "device-added": ("status", "D5:.8~.5|-.2 A5@.12:.8~.7|.2"),
    "device-removed": ("status", "A5:.8~.5|.2 E5@.12:.8~.7|-.2"),
    "network-connectivity-established": ("status", "G5:.6~.5 A5@.07:.6~.5 E6@.14:.7~.7"),
    "network-connectivity-lost": ("status", "E6:.6~.5 A5@.07:.6~.5 D5@.14:.7~.7"),
    "battery-low": ("notice", "A5:.8 G5@.15:.8 D5@.3:.9"),
    "battery-caution": ("alert", "A5 G5@.12 D5@.24 A5@.6 G5@.72 D5@.84~1.2"),
    "power-plug": ("status", "F4:.8~.6 C5@.08:.7~.6 A5@.16:.7~.7"),
    "power-unplug": ("status", "A5:.7~.6 C5@.08:.7~.6 F4@.16:.8~.7"),
    "desktop-login": ("session", [calm_pad("F3|-.6 C4|.6 G4:.8|-.3 A4:.8|.3", 2.6, .45, 1.6, .22),
                                  "F5@.15:.6|-.4 G5@.33:.6|-.1 A5@.51:.7|.1 C6@.69:.7|.4 G6@.96:.6~1.7"]),
    "desktop-logout": ("session", [calm_pad("D4|-.5 A4|.5 E5:.5", 1.9, .2, 1.4, .22),
                                   "E6:.6|.3 C6@.15:.6 G5@.3:.7 A5@.5:.7~1.5|-.3"]),
    "desktop-screen-lock": ("status", "C6:.7~.5 G5@.09:.8~.7"),
    "desktop-screen-unlock": ("status", "G5:.7~.5 C6@.09:.7~.5 D6@.18:.7~.7"),
    "authentication-error": ("notice", "F#4:1~.6 C4:.8~.6 F4@.16:1~.8 B3@.16:.8~.8"),
    "dialog-information": ("notice", "C6:.7 G6@.08:.6"),
    "dialog-question": ("notice", "A5:.7 D6@.13:.7 C6@.26:.7~1.1"),
    "dialog-warning": ("notice", "D5:.9 G#5:.7 D5@.02:.4~1.2"),
    "dialog-error": ("alert", "C4 F#4:.8 G4:.5 C3:.6~1.2"),
    "bell": ("notice", "G5:.8 C6:.4"),
    "window-new": ("touch", [hit(.12, 1500, .9, 0, .6, 1.5, 0, .05), "C6:.2~.15"]),
    "window-close": ("touch", [hit(.12, 900, .9, 0, .6, 2, 0, .03), "G5:.2~.15"]),
    "menu-popup": ("touch", [hit(.04, 2400, .7, 0, 1, 2, 0, .008)]),
    "button-pressed": ("touch", [hit(.012, 2800, .6), hit(.015, 1600, .6, .03, .5)]),
})


# --- timber: marimba, kalimba and knuckles on a board, G major pentatonic -----

def timber_note(mix, pitch, start, velocity, decay, pan):
    mix.add(start, synth.modal(pitch, [
        (1, velocity, .42 * decay), (3.93, .3 * velocity, .13 * decay),
        (9.6, .1 * velocity ** 2, .05 * decay), (1.004, .25 * velocity, .3 * decay),
    ], attack=0.0015), pan)
    mix.add(start, [.16 * velocity * v for v in noise(mix.random, .022, min(pitch * 2.6, 2600), .5, .0008)], pan)


def knock(at=0.0, pitch=210, level=1.0, pan=0.0):
    def play(mix):
        mix.add(at, [level * v for v in synth.modal(
            pitch, [(1, .9, .13), (2.4, .5, .08), (4.1, .25, .045), (6.2, .12, .03)], .0012)], pan)
        mix.add(at, [.35 * level * v for v in noise(mix.random, .02, 1200, .6, .0006)], pan)
    return play


TIMBER = Theme(timber_note, lambda mix: synth.room(mix, 0.12, 0.35, 0.6, 0.25), {
    "notification": ("notice", "G4:.8|-.3 D5@.09|.1 B4@.18:.8|.3"),
    "notification-low": ("status", [knock(0, 330, .8), "G4@.01:.4"]),
    "notification-critical": ("alert", "D5 G4:.7 D5@.13 G4@.13:.7 D5@.26 G4@.26:.7 E5@.42~1.4"),
    "message-new-instant": ("notice", [knock(0, 280, .5), "E5@.07:.8|-.2 G5@.14:.8|.2"]),
    "message-new-email": ("notice", "D4:.7|-.3 G4@.08:.8 A4@.16:.8 E5@.27:1~1.3|.3"),
    "phone-incoming-call": ("alert", "G5|-.2 E5@.1|.2 G5@.2|-.2 D5@.3|.2 G5@.75|-.2 E5@.85|.2 G5@.95|-.2 D5@1.05~1.3|.2"),
    "complete": ("notice", "G4:.8|-.2 B4@.07:.8 D5@.14:.9 G5@.21:.9~1.3|.2"),
    "alarm-clock-elapsed": ("alert", " ".join(
        f"{pitch}@{start + .09 * step:.2f}" for start in (0, .6, 1.2)
        for step, pitch in enumerate(("E5", "G5", "E5", "B5")))),
    "audio-volume-change": ("touch", [knock(0, 420, 1)]),
    "screen-capture": ("status", [knock(0, 520, .8), knock(.06, 380, .9), hit(.05, 1600, .6, .06, .5)]),
    "screen-recording-start": ("status", [knock(0, 260, .7), "D5@.08:.9"]),
    "screen-recording-stop": ("status", ["D5:.9~.6", knock(.1, 260, .8)]),
    "device-added": ("status", [knock(0, 230, .6), "D5@.07:.9 G5@.15:.9"]),
    "device-removed": ("status", ["G5:.9 D5@.08:.9", knock(.17, 230, .6)]),
    "network-connectivity-established": ("status", "G4:.8 A4@.06:.8 D5@.12:.9"),
    "network-connectivity-lost": ("status", "D5:.8 A4@.06:.8 G4@.12:.9"),
    "battery-low": ("notice", "B4:.9 G4@.14:.9 E4@.28~1.3"),
    "battery-caution": ("alert", [knock(0, 190), "B4@.02 G4@.13 E4@.24", knock(.55, 190), "B4@.57 G4@.68 E4@.79~1.4"]),
    "power-plug": ("status", [knock(0, 170, .9), "G4@.06:.8 G5@.14:.6"]),
    "power-unplug": ("status", ["G5:.6 G4@.08:.8", knock(.16, 170, .9)]),
    "desktop-login": ("session", [knock(0, 200, .5), "G3@.05:.9~2 D4@.05:.6~1.6 "
                                  "G4@.12:.7|-.3 B4@.22:.7|-.1 D5@.32:.8|.1 E5@.42:.8|.3 A5@.6:.8~1.6 D5@.6:.6~1.6"]),
    "desktop-logout": ("session", ["A5:.7|.3 E5@.1:.7|.1 D5@.2:.7|-.1 G4@.32:.9~1.6|-.3 G3@.32:.8~2", knock(.62, 180, .5)]),
    "desktop-screen-lock": ("status", [knock(0, 300, .9), knock(.1, 200, 1), "G3@.1:.5"]),
    "desktop-screen-unlock": ("status", [knock(0, 200, .9), knock(.09, 300, .8), "D5@.16:.7"]),
    "authentication-error": ("notice", [knock(0, 150, 1), knock(.13, 140, 1), "C#4:.6~.5 C4@.13:.7~.6"]),
    "dialog-information": ("notice", "D5:.9 G5@.09:.8"),
    "dialog-question": ("notice", "B4:.9 D5@.1:.8 A5@.21:.8"),
    "dialog-warning": ("notice", [knock(0, 240), knock(.12, 240), "E4@.12:.9~1.2"]),
    "dialog-error": ("alert", [knock(0, 130), "D3~1.3 G#3:.8", knock(.16, 125), "D3@.16~1.5 G#3@.16:.8"]),
    "bell": ("notice", "D5~1.4"),
    "window-new": ("touch", [knock(0, 460, .7), knock(.04, 560, .5)]),
    "window-close": ("touch", [knock(0, 560, .5), knock(.04, 400, .7)]),
    "menu-popup": ("touch", [knock(0, 620, .8)]),
    "button-pressed": ("touch", [hit(.014, 1500, .5), knock(0, 700, .3)]),
})


# --- pocket: two pulse voices, stepped envelopes and tiny arpeggios, C major --

def pocket_note(mix, pitch, start, velocity, decay, pan):
    seconds = .2 * decay
    tone = pulse([pitch], seconds, .25, .001, .008, 15, seconds * 1.05)
    mix.add(start, [.5 * velocity * value for value in synth.lowpass(tone, 7500)], pan * .5)


def arpeggio(names, seconds, at=0.0, level=0.5, duty=0.5):
    pitches = [hz(name) for name in names.split()]
    return voice(lambda: synth.lowpass(
        pulse(pitches, seconds, duty, .001, .01, 15, seconds * 1.05), 7500), at, level)


def zap(low, high, seconds, at=0.0, level=0.5):
    count = max(2, round(seconds * 60))
    pitches = [low * (high / low) ** (index / (count - 1)) for index in range(count)]
    return voice(lambda: synth.lowpass(pulse(pitches, seconds, .5, .001, .006, 15, seconds * 1.4), 7500), at, level)


POCKET = Theme(pocket_note, lambda mix: None, {
    "notification": ("notice", "E5:.9~.6 G5@.07:.9~.6 C6@.14~1.3"),
    "notification-low": ("status", "G5:.8~.8"),
    "notification-critical": ("alert", " ".join(f"{p}@{.09 * i:.2f}~.7" for i, p in enumerate(("C6", "F#5") * 3)) + " C6@.54~1.3"),
    "message-new-instant": ("notice", [zap(400, 900, .06), "C6@.07~.6 E6@.14~1"]),
    "message-new-email": ("notice", "C5~.6 E5@.07~.6 G5@.14~.6 E5@.21~.6 G5@.28~.6 C6@.35~1.4"),
    "phone-incoming-call": ("alert", [arpeggio("E6 G6", .38), arpeggio("C6 E6", .38, .45), arpeggio("E6 G6", .38, 1.0), arpeggio("C6 E6", .38, 1.45)]),
    "complete": ("notice", ["C5~.5 E5@.06~.5 G5@.12~.5", arpeggio("C6 E6 G6", .4, .18, .5, .25)]),
    "alarm-clock-elapsed": ("alert", [arpeggio("C6 E6 G6 C7", .3), arpeggio("C6 E6 G6 C7", .3, .42), arpeggio("D6 F#6 A6 D7", .5, .84)]),
    "audio-volume-change": ("touch", "C6:.8~.2"),
    "screen-capture": ("status", [hit(.05, 6000, 1.2, 0, .8, 1), hit(.07, 4000, 1.2, .07, .8, 1), "C7@.08:.4~.4"]),
    "screen-recording-start": ("status", "C6~.5 C6@.12~.5 G6@.24~.9"),
    "screen-recording-stop": ("status", "G6~.5 C6@.12~.9"),
    "device-added": ("status", [zap(300, 1200, .12), "G6@.12:.8~.6"]),
    "device-removed": ("status", ["G6:.8~.4", zap(1200, 300, .14, .07)]),
    "network-connectivity-established": ("status", "C5~.4 G5@.05~.4 C6@.1~.4 G6@.15~.8"),
    "network-connectivity-lost": ("status", "G6~.4 C6@.05~.4 G5@.1~.4 C5@.15~.8"),
    "battery-low": ("notice", "E5~.7 C5@.12~.7 A4@.24~1.3"),
    "battery-caution": ("alert", "E5~.6 C5@.1~.6 A4@.2~.8 E5@.45~.6 C5@.55~.6 A4@.65~.8 E5@.9~.6 C5@1.0~.6 A4@1.1~1.3"),
    "power-plug": ("status", [zap(200, 1600, .22), arpeggio("C6 G6", .15, .22)]),
    "power-unplug": ("status", [zap(1600, 200, .25)]),
    "desktop-login": ("session", ["C4:.8~2.2 G4:.6~2.2", "C5@.0~.6 E5@.09~.6 G5@.18~.6 B5@.27~.6 G5@.36~.6 D6@.45~.8",
                                  arpeggio("C6 E6 G6 B6", .8, .56, .5, .25), "C4@.56:.8~3"]),
    "desktop-logout": ("session", ["G6~.6 E6@.09~.6 C6@.18~.6 G5@.27~.8", arpeggio("C5 E5 G5", .5, .38, .5, .25)]),
    "desktop-screen-lock": ("status", "C6~.4 G5@.06~.4 C5@.12~.8"),
    "desktop-screen-unlock": ("status", "C5~.4 G5@.06~.4 C6@.12~.8"),
    "authentication-error": ("notice", [zap(220, 180, .14, 0, .8), zap(200, 110, .26, .17, .8)]),
    "dialog-information": ("notice", "G5~.5 C6@.07~1"),
    "dialog-question": ("notice", "C5~.5 E5@.08~.5 A5@.16~.5 B5@.24~1"),
    "dialog-warning": ("notice", "A4~.8 A5@.02:.6~.8 A4@.18~.8 A5@.2:.6~.8"),
    "dialog-error": ("alert", [hit(.18, 900, 1.4, 0, .6, 1.5), zap(330, 80, .4, 0, .8)]),
    "bell": ("notice", [arpeggio("C6 G6", .35)]),
    "window-new": ("touch", [zap(500, 1000, .05)]),
    "window-close": ("touch", [zap(1000, 500, .05)]),
    "menu-popup": ("touch", "E6:.8~.12"),
    "button-pressed": ("touch", "C6:.8~.08"),
})


THEMES = {
    "calm": CALM,
    "glass": GLASS,
    "terminal": TERMINAL,
    "millennium": MILLENNIUM,
    "timber": TIMBER,
    "pocket": POCKET,
}
