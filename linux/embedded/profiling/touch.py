#!/usr/bin/env python3
"""Injects touches into a multi-touch screen, to drive the app without a hand.

    sudo touch.py DEVICE tap X Y
    sudo touch.py DEVICE longpress X Y [ms]
    sudo touch.py DEVICE swipe X1 Y1 X2 Y2 [ms]

DEVICE is the screen's evdev node, such as a path under /dev/input/by-id/.
X and Y are in the device's own coordinates, which on most HDMI touch screens
are the screen's pixels. The events go into the device node, so the app reads
them as it reads a finger.
"""

import struct
import sys
import time

EV_SYN, EV_KEY, EV_ABS = 0, 1, 3
SYN_REPORT = 0
BTN_TOUCH = 0x14A
ABS_X, ABS_Y = 0, 1
ABS_MT_SLOT, ABS_MT_POSITION_X, ABS_MT_POSITION_Y, ABS_MT_TRACKING_ID = 47, 53, 54, 57


class Screen:
    def __init__(self, path):
        self.device = open(path, "wb", buffering=0)
        self.tracking = int(time.time()) % 60000

    def event(self, kind, code, value):
        now = time.time()
        self.device.write(struct.pack("llHHi", int(now), int((now % 1) * 1e6), kind, code, value))

    def report(self):
        self.event(EV_SYN, SYN_REPORT, 0)

    def position(self, x, y):
        self.event(EV_ABS, ABS_MT_POSITION_X, x)
        self.event(EV_ABS, ABS_MT_POSITION_Y, y)
        self.event(EV_ABS, ABS_X, x)
        self.event(EV_ABS, ABS_Y, y)

    def down(self, x, y):
        self.event(EV_ABS, ABS_MT_SLOT, 0)
        self.event(EV_ABS, ABS_MT_TRACKING_ID, self.tracking)
        self.event(EV_KEY, BTN_TOUCH, 1)
        self.position(x, y)
        self.report()

    def move(self, x, y):
        self.position(x, y)
        self.report()

    def up(self):
        self.event(EV_ABS, ABS_MT_TRACKING_ID, -1)
        self.event(EV_KEY, BTN_TOUCH, 0)
        self.report()


def main():
    if len(sys.argv) < 5:
        sys.exit(__doc__)
    screen = Screen(sys.argv[1])
    command = sys.argv[2]
    values = [int(v) for v in sys.argv[3:]]
    if command == "tap":
        screen.down(values[0], values[1])
        time.sleep(0.06)
        screen.up()
    elif command == "longpress":
        screen.down(values[0], values[1])
        time.sleep((values[2] if len(values) > 2 else 800) / 1000)
        screen.up()
    elif command == "swipe":
        x1, y1, x2, y2 = values[:4]
        ms = values[4] if len(values) > 4 else 300
        steps = max(2, ms // 16)
        screen.down(x1, y1)
        for i in range(1, steps + 1):
            time.sleep(ms / 1000 / steps)
            screen.move(x1 + (x2 - x1) * i // steps, y1 + (y2 - y1) * i // steps)
        screen.up()
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
