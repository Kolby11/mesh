"""A small deterministic synthesizer for interface sounds.

Standard library only. Everything is computed in double precision at 48 kHz in
stereo; noise comes from seeded generators, so a score always renders to the
same samples.
"""

import math
import random
import re

RATE = 48000
TAU = 2 * math.pi
# Sample peak ceiling. Vorbis and inter-sample overshoot stay below -1 dBTP.
PEAK_CEILING = 10 ** (-3.5 / 20)

_STEPS = {"C": -9, "D": -7, "E": -5, "F": -4, "G": -2, "A": 0, "B": 2}
_NOTE = re.compile(r"([A-G])([#b]?)(\d)(?:@([\d.]+))?(?::([\d.]+))?(?:~([\d.]+))?(?:\|(-?[\d.]+))?$")


def hz(name):
    letter, accidental, octave = re.match(r"([A-G])([#b]?)(\d)$", name).groups()
    step = _STEPS[letter] + {"#": 1, "b": -1, "": 0}[accidental] + 12 * (int(octave) - 4)
    return 440.0 * 2 ** (step / 12)


def notes(score):
    """Parse "A4@0.1:0.8~1.5|-0.3": pitch, start, velocity, decay scale, pan."""
    for token in score.split():
        letter, accidental, octave, start, velocity, decay, pan = _NOTE.match(token).groups()
        yield (hz(letter + accidental + octave), float(start or 0), float(velocity or 1),
               float(decay or 1), float(pan or 0))


class Mix:
    """A growing stereo buffer that voices add themselves to."""

    def __init__(self, seed):
        self.left = []
        self.right = []
        self.random = random.Random(seed)

    def add(self, start, samples, pan=0.0):
        first = int(start * RATE)
        missing = first + len(samples) - len(self.left)
        if missing > 0:
            self.left.extend([0.0] * missing)
            self.right.extend([0.0] * missing)
        angle = (pan + 1) * math.pi / 4
        gain_left, gain_right = math.cos(angle) * math.sqrt(2), math.sin(angle) * math.sqrt(2)
        for index, value in enumerate(samples, first):
            self.left[index] += value * gain_left
            self.right[index] += value * gain_right


def attack_ramp(samples, seconds):
    count = min(len(samples), max(1, int(seconds * RATE)))
    for index in range(count):
        samples[index] *= 0.5 - 0.5 * math.cos(math.pi * index / count)
    return samples


def modal(frequency, partials, attack=0.004, detune=0.0):
    """Struck resonator: `partials` are (ratio, level, decay seconds to -60 dB)."""
    longest = max(decay for _, _, decay in partials)
    out = [0.0] * int(longest * RATE)
    for ratio, level, decay in partials:
        pitches = [frequency * ratio]
        if detune:
            pitches = [frequency * ratio * (1 - detune), frequency * ratio * (1 + detune)]
        for pitch in pitches:
            if pitch > RATE * 0.42:
                continue
            step = TAU * pitch / RATE
            fall = 10 ** (-3 / (decay * RATE))
            real, imaginary = 0.0, level / len(pitches)
            turn, lift = math.cos(step) * fall, math.sin(step) * fall
            for index in range(int(decay * RATE)):
                out[index] += real
                real, imaginary = real * turn + imaginary * lift, imaginary * turn - real * lift
    return attack_ramp(out, attack)


def fm(frequency, ratio, index, decay, brightness_decay, attack=0.004):
    """Two-operator FM whose brightness falls faster than its level."""
    count = int(decay * RATE)
    carrier, modulator = TAU * frequency / RATE, TAU * frequency * ratio / RATE
    out = [0.0] * count
    for sample in range(count):
        seconds = sample / RATE
        depth = index * math.exp(-seconds * 6.9 / brightness_decay)
        level = math.exp(-seconds * 6.9 / decay)
        out[sample] = level * math.sin(carrier * sample + depth * math.sin(modulator * sample))
    return attack_ramp(out, attack)


def pad(frequency, seconds, attack, release, cents=6):
    """Warm sustained voice: three slightly detuned stacks of soft partials."""
    count = int(seconds * RATE)
    out = [0.0] * count
    for spread in (-cents, 0, cents):
        pitch = frequency * 2 ** (spread / 1200)
        for harmonic, level in ((1, 1.0), (2, 0.36), (3, 0.16), (4, 0.06)):
            step = TAU * pitch * harmonic / RATE
            phase = spread * 0.7 + harmonic
            for index in range(count):
                out[index] += level / 3 * math.sin(phase + step * index)
    rise, fall = int(attack * RATE), int(release * RATE)
    for index in range(count):
        gain = 1.0
        if index < rise:
            gain = 0.5 - 0.5 * math.cos(math.pi * index / rise)
        if index > count - fall:
            gain *= 0.5 - 0.5 * math.cos(math.pi * (count - index) / fall)
        out[index] *= gain
    return out


def _blep(phase, step):
    if phase < step:
        phase /= step
        return phase + phase - phase * phase - 1
    if phase > 1 - step:
        phase = (phase - 1) / step
        return phase * phase + phase + phase + 1
    return 0.0


def pulse(frequencies, seconds, duty=0.5, attack=0.002, release=0.02, steps=0, decay=0.0):
    """Band-limited pulse. `frequencies` play in turn at 60 Hz when several
    are given; `steps` quantizes the falling level like a 4-bit chip."""
    count = int(seconds * RATE)
    out = [0.0] * count
    phase = 0.0
    fall = max(1, int(release * RATE))
    for index in range(count):
        frequency = frequencies[int(index / RATE * 60) % len(frequencies)]
        step = frequency / RATE
        value = 1.0 if phase < duty else -1.0
        value += _blep(phase, step) - _blep((phase - duty) % 1.0, step)
        value -= 2 * duty - 1
        level = 1.0
        if decay:
            level = max(0.0, 1 - index / RATE / decay)
        if steps:
            level = math.ceil(level * steps) / steps
        out[index] = value * level * min(1.0, (count - index) / fall)
        phase = (phase + step) % 1.0
    return attack_ramp(out, attack)


def sweep(start, end, seconds, attack=0.004, harmonics=((1, 1.0),)):
    """A tone gliding between two pitches while it dies away."""
    count = int(seconds * RATE)
    out = [0.0] * count
    phase = 0.0
    for index in range(count):
        progress = index / count
        phase += TAU * start * (end / start) ** progress / RATE
        level = (1 - progress) ** 2
        out[index] = level * sum(gain * math.sin(phase * harmonic) for harmonic, gain in harmonics)
    return attack_ramp(out, attack)


def noise(rng, seconds, center, width, attack=0.001, curve=3.0):
    """Band-passed noise burst (state variable filter)."""
    count = int(seconds * RATE)
    tune = 2 * math.sin(math.pi * min(center, RATE / 7) / RATE)
    low = band = 0.0
    out = [0.0] * count
    for index in range(count):
        high = rng.uniform(-1, 1) - low - width * band
        band += tune * high
        low += tune * band
        out[index] = band * width * (1 - index / count) ** curve
    return attack_ramp(out, attack)


def lowpass(samples, cutoff):
    amount = 1 - math.exp(-TAU * cutoff / RATE)
    state = 0.0
    out = []
    for value in samples:
        state += amount * (value - state)
        out.append(state)
    return out


def _comb(samples, delay, feedback, damping):
    line = [0.0] * delay
    stored = 0.0
    out = []
    position = 0
    for value in samples:
        heard = line[position]
        stored = heard * (1 - damping) + stored * damping
        line[position] = value + stored * feedback
        out.append(heard)
        position = position + 1 if position + 1 < delay else 0
    return out


def _allpass(samples, delay, gain=0.5):
    line = [0.0] * delay
    out = []
    position = 0
    for value in samples:
        heard = line[position]
        line[position] = value + heard * gain
        out.append(heard - line[position] * gain)
        position = position + 1 if position + 1 < delay else 0
    return out


def room(mix, wet, seconds, damping=0.4, tail=None):
    """Schroeder reverb with different delays per side, for width."""
    extra = [0.0] * int((seconds if tail is None else tail) * RATE)
    dry = [mix.left + extra, mix.right + extra]
    send = [(left + right) / 2 for left, right in zip(*dry)]
    sides = []
    for side, shift in zip(dry, (0, 37)):
        total = [0.0] * len(send)
        for delay in (1433, 1601, 1867, 2053):
            delay += shift
            feedback = 10 ** (-3 * delay / (seconds * RATE))
            for index, value in enumerate(_comb(send, delay, feedback, damping)):
                total[index] += value / 4
        diffuse = _allpass(_allpass(total, 347 + shift), 113 + shift)
        sides.append([a + b * wet for a, b in zip(side, diffuse)])
    mix.left, mix.right = sides


def _biquad(samples, b0, b1, b2, a1, a2):
    x1 = x2 = y1 = y2 = 0.0
    out = []
    for value in samples:
        result = b0 * value + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2
        x1, x2, y1, y2 = value, x1, result, y1
        out.append(result)
    return out


def momentary_loudness(left, right):
    """Highest BS.1770 momentary loudness (400 ms) in LUFS. Sounds shorter than
    the window count with the silence around them, which is how a short click
    comes out quieter than a chord of the same peak."""
    energy = [0.0] * len(left)
    for side in (left, right):
        shelf = _biquad(side, 1.53512485958697, -2.69169618940638, 1.19839281085285,
                        -1.69065929318241, 0.73248077421585)
        weighted = _biquad(shelf, 1.0, -2.0, 1.0, -1.99004745483398, 0.99007225036621)
        for index, value in enumerate(weighted):
            energy[index] += value * value
    window = int(0.4 * RATE)
    total = best = 0.0
    for index, value in enumerate(energy):
        total += value
        if index >= window:
            total -= energy[index - window]
        best = max(best, total)
    return -0.691 + 10 * math.log10(max(best / window, 1e-12))


def finish(mix, loudness):
    """Remove DC, trim the inaudible tail, fade both ends and set the level.
    Returns the sides and the loudness reached, which is lower than asked when
    the peak ceiling comes first."""
    sides = []
    for side in (mix.left, mix.right):
        slow = lowpass(side, 12)
        sides.append([value - base for value, base in zip(side, slow)])
    left, right = sides
    peak = max(max(map(abs, left)), max(map(abs, right)))
    end = len(left)
    while end > 1 and max(abs(left[end - 1]), abs(right[end - 1])) < peak * 0.002:
        end -= 1
    end = min(len(left), end + int(0.01 * RATE))
    left, right = left[:end], right[:end]
    ramp_in = int(0.001 * RATE)
    ramp_out = min(end // 3, int(0.03 * RATE))
    for side in (left, right):
        for index in range(ramp_in):
            side[index] *= index / ramp_in
        for index in range(ramp_out):
            side[end - 1 - index] *= 0.5 - 0.5 * math.cos(math.pi * index / ramp_out)
    gain = 10 ** ((loudness - momentary_loudness(left, right)) / 20)
    gain = min(gain, PEAK_CEILING / max(max(map(abs, left)), max(map(abs, right))))
    left = [value * gain for value in left]
    right = [value * gain for value in right]
    return left, right, momentary_loudness(left, right)
