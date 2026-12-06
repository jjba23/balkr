#!/usr/bin/env python3
"""Draw bálkr's mark set on one grid.

Run it to regenerate the set, then rebuild the bar with =cargo build=:

    python3 resources/icons/marks.py resources/icons

The SVGs are committed, so a build never runs this: the bar only carries the
artwork, and this file is here so the next change to the set starts from the
same vocabulary instead of from sixty-nine hand-computed outlines.

GTK's symbolic path paints fills and drops strokes (verified against
GtkIconPaintable.snapshot_symbolic: a stroked path, and the same path filled,
render as one ink or none), so every mark is emitted as filled subpaths: a
stroke is written as the region a round-capped line would cover, a ring as an
outer disc with a reversed inner disc.  A =fill="none"= shape would paint solid
and a =stroke= would vanish, which is why the vocabulary below exists at all.

The vocabulary is the one a familiar icon set is drawn with:

    W          the ink weight, in grid units at 16 px
    GAUGE      one dial over the whole set, to make the marks heavier or finer
               without redrawing one of them
    disc       a filled circle
    ring       a disc with a hole
    arc        an annular sector with round caps
    capsule    a round-capped line
    polyline   a chain of capsules with round joins
    rrect      a rounded rectangle, filled or as a rim
    poly       a filled polygon
    rpoly      a filled polygon with rounded corners
    rpoly_rim  a polygon drawn as a rim one weight wide

Every primitive takes a direction: +1 fills, -1 erases (the winding runs the
other way, so a nonzero fill subtracts it from the mark underneath).  An
erasure only works *inside* the mark it cuts: a reversed shape that reaches
outside fills the outside.  A disarmed mark therefore does not erase a band
through itself -- it leaves the crossings out (see `cut`) and draws the slash,
which is how the Wi-Fi and Bluetooth marks keep their strokes.
"""
import math
import os
import sys

W = 1.45  # the weight most marks are drawn at, before the gauge below

# One dial for the whole set: the weights below are the shapes' own proportions,
# and this puts them on the bar's line weight, about 1.6 units at 16 px.
GAUGE = 1.1


def f(value):
    text = f"{value:.2f}".rstrip("0").rstrip(".")
    return "0" if text in ("-0", "") else text


def area(points):
    total = 0.0
    for index, (x1, y1) in enumerate(points):
        x2, y2 = points[(index + 1) % len(points)]
        total += x1 * y2 - x2 * y1
    return total / 2.0


def oriented(points, direction):
    points = list(points)
    if (area(points) > 0) != (direction > 0):
        points.reverse()
    return points


def sweep(direction):
    return 1 if direction > 0 else 0


def tokens(shape):
    """A path as (command, numbers) pairs, which is all `moved` needs."""
    found = []
    number = ""
    command = None
    values = []

    for character in shape:
        if character.isalpha():
            if number:
                values.append(float(number))
                number = ""
            if command:
                found.append((command, values))
            command, values = character, []
        elif character in "0123456789.-":
            number += character
        elif number:
            values.append(float(number))
            number = ""

    if number:
        values.append(float(number))
    if command:
        found.append((command, values))

    return found


def moved(shape, dx=0.0, dy=0.0):
    """`shape` translated onto the grid.

    A mark is centred on the ink it paints, and a few -- a bell's clapper, a
    cup's handle, a leaf's stem -- lean away from the box on their own.  Nudging
    the finished path keeps each drawing readable as the shape it is, instead of
    baking a correction into every coordinate.
    """
    out = []

    for command, values in tokens(shape):
        if command in ("M", "L"):
            values = [
                value + (dx if index % 2 == 0 else dy)
                for index, value in enumerate(values)
            ]
        elif command == "A":
            values = list(values)
            for start in range(0, len(values) - 6, 7):
                values[start + 5] += dx
                values[start + 6] += dy

        out.append(command + " ".join(f(value) for value in values))

    return "".join(out)


def poly(points, direction=1):
    points = oriented(points, direction)
    out = f"M{f(points[0][0])} {f(points[0][1])}"
    for x, y in points[1:]:
        out += f"L{f(x)} {f(y)}"
    return out + "Z"


def rpoly(points, radius, direction=1):
    """A filled polygon whose corners are arcs of `radius`."""
    points = oriented(points, direction)
    count = len(points)
    entries, exits = [], []
    for index in range(count):
        previous = points[index - 1]
        current = points[index]
        following = points[(index + 1) % count]
        entry = unit(previous[0] - current[0], previous[1] - current[1])
        leave = unit(following[0] - current[0], following[1] - current[1])
        reach = min(
            radius,
            math.dist(previous, current) / 2.0,
            math.dist(current, following) / 2.0,
        )
        entries.append((current[0] + entry[0] * reach, current[1] + entry[1] * reach))
        exits.append((current[0] + leave[0] * reach, current[1] + leave[1] * reach))

    out = f"M{f(exits[0][0])} {f(exits[0][1])}"
    for index in range(1, count + 1):
        entry = entries[index % count]
        out += f"L{f(entry[0])} {f(entry[1])}"
        leave = exits[index % count]
        out += (
            f"A{f(radius)} {f(radius)} 0 0 {sweep(direction)}"
            f" {f(leave[0])} {f(leave[1])}"
        )
    return out + "Z"


def unit(dx, dy):
    length = math.hypot(dx, dy)
    if length == 0:
        return (0.0, 0.0)
    return (dx / length, dy / length)


def disc(cx, cy, r, direction=1):
    s = sweep(direction)
    return (
        f"M{f(cx + r)} {f(cy)}"
        f"A{f(r)} {f(r)} 0 1 {s} {f(cx - r)} {f(cy)}"
        f"A{f(r)} {f(r)} 0 1 {s} {f(cx + r)} {f(cy)}Z"
    )


def ellipse(cx, cy, rx, ry, direction=1):
    s = sweep(direction)
    return (
        f"M{f(cx + rx)} {f(cy)}"
        f"A{f(rx)} {f(ry)} 0 1 {s} {f(cx - rx)} {f(cy)}"
        f"A{f(rx)} {f(ry)} 0 1 {s} {f(cx + rx)} {f(cy)}Z"
    )


def ring(cx, cy, r, weight=W):
    weight *= GAUGE

    return disc(cx, cy, r + weight / 2.0) + disc(cx, cy, r - weight / 2.0, -1)


def ellipse_ring(cx, cy, rx, ry, weight=W):
    weight *= GAUGE

    return ellipse(cx, cy, rx + weight / 2.0, ry + weight / 2.0) + ellipse(
        cx, cy, rx - weight / 2.0, ry - weight / 2.0, -1
    )


def on_circle(cx, cy, r, degrees):
    angle = math.radians(degrees)
    return (cx + r * math.cos(angle), cy + r * math.sin(angle))


def arc(cx, cy, r, start, end, weight=W, caps=True):
    """An annular sector from `start` to `end` degrees, 0 at 3 o'clock, growing
    clockwise on the grid."""
    while end < start:
        end += 360.0
    weight *= GAUGE
    outer, inner = r + weight / 2.0, r - weight / 2.0
    out0 = on_circle(cx, cy, outer, start)
    out1 = on_circle(cx, cy, outer, end)
    in0 = on_circle(cx, cy, inner, start)
    in1 = on_circle(cx, cy, inner, end)
    large = 1 if end - start > 180 else 0
    out = (
        f"M{f(out0[0])} {f(out0[1])}"
        f"A{f(outer)} {f(outer)} 0 {large} 1 {f(out1[0])} {f(out1[1])}"
        f"L{f(in1[0])} {f(in1[1])}"
        f"A{f(inner)} {f(inner)} 0 {large} 0 {f(in0[0])} {f(in0[1])}Z"
    )
    if caps:
        start_cap = on_circle(cx, cy, r, start)
        end_cap = on_circle(cx, cy, r, end)
        out += disc(start_cap[0], start_cap[1], weight / 2.0)
        out += disc(end_cap[0], end_cap[1], weight / 2.0)
    return out


def capsule(x1, y1, x2, y2, weight=W, direction=1):
    weight *= GAUGE
    (dx, dy) = unit(x2 - x1, y2 - y1)
    nx, ny = -dy * weight / 2.0, dx * weight / 2.0
    quad = poly(
        [
            (x1 + nx, y1 + ny),
            (x2 + nx, y2 + ny),
            (x2 - nx, y2 - ny),
            (x1 - nx, y1 - ny),
        ],
        direction,
    )
    return (
        disc(x1, y1, weight / 2.0, direction)
        + disc(x2, y2, weight / 2.0, direction)
        + quad
    )


def polyline(points, weight=W, direction=1):
    out = ""
    for index in range(len(points) - 1):
        (x1, y1), (x2, y2) = points[index], points[index + 1]
        out += capsule(x1, y1, x2, y2, weight, direction)
    for x, y in points[1:-1]:
        out += disc(x, y, weight / 2.0, direction)
    return out


def rrect(x0, y0, x1, y1, radius, direction=1):
    return rpoly(
        [(x0, y0), (x1, y0), (x1, y1), (x0, y1)], radius, direction
    )


def rrect_ring(x0, y0, x1, y1, radius, weight=W):
    weight *= GAUGE
    inner = max(radius - weight, 0.15)
    return rrect(x0, y0, x1, y1, radius) + rrect(
        x0 + weight, y0 + weight, x1 - weight, y1 - weight, inner, -1
    )


def inset(points, distance):
    """A convex polygon shrunk by `distance` on every edge."""
    points = oriented(points, 1)
    lines = []
    for index, current in enumerate(points):
        following = points[(index + 1) % len(points)]
        dx, dy = unit(following[0] - current[0], following[1] - current[1])
        # The inward normal of a clockwise polygon is to its left on the grid.
        nx, ny = -dy, dx
        lines.append(
            (
                (current[0] + nx * distance, current[1] + ny * distance),
                (dx, dy),
            )
        )
    out = []
    for index, (point, direction) in enumerate(lines):
        other, other_direction = lines[index - 1]
        denominator = direction[0] * other_direction[1] - direction[1] * other_direction[0]
        if abs(denominator) < 1e-9:
            out.append(point)
            continue
        diff = (other[0] - point[0], other[1] - point[1])
        t = (diff[0] * other_direction[1] - diff[1] * other_direction[0]) / denominator
        out.append((point[0] + direction[0] * t, point[1] + direction[1] * t))
    return out


def rpoly_rim(points, radius, weight=W):
    """A polygon drawn as a rim one weight wide."""
    weight *= GAUGE

    return rpoly(points, radius) + rpoly(
        inset(points, weight), max(radius - weight, 0.1), -1
    )


def crescent(centre, r, bite_centre, bite_r):
    """The sliver of one disc that a second disc does not cover."""
    (x1, y1), (x2, y2) = centre, bite_centre
    d = math.dist(centre, bite_centre)
    a = (r * r - bite_r * bite_r + d * d) / (2 * d)
    height = math.sqrt(max(r * r - a * a, 0.0))
    base = (x1 + a * (x2 - x1) / d, y1 + a * (y2 - y1) / d)
    offset = (-(y2 - y1) * height / d, (x2 - x1) * height / d)
    first = (base[0] + offset[0], base[1] + offset[1])
    second = (base[0] - offset[0], base[1] - offset[1])

    def angle(point, around):
        return math.degrees(
            math.atan2(point[1] - around[1], point[0] - around[0])
        )

    # The outer edge is the long way round, away from the bite; the inner edge
    # follows the bite back.
    a1, a2 = angle(first, centre), angle(second, centre)
    b1, b2 = angle(first, bite_centre), angle(second, bite_centre)
    if (a2 - a1) % 360 < 180:
        a1, a2 = a2, a1
    if (b2 - b1) % 360 > 180:
        b1, b2 = b2, b1

    out = ""
    out += capsule(0, 0, 0, 0, 0.001)  # keeps the doc honest, dropped below
    out = ""
    out += arc_wedge(centre, r, a1, a2)
    out += arc_wedge(bite_centre, bite_r, b1, b2)
    return out


def arc_wedge(centre, r, start, end):
    """One edge of a crescent: a plain arc, no caps, wound with the crescent."""
    while end < start:
        end += 360.0
    p0 = on_circle(centre[0], centre[1], r, start)
    p1 = on_circle(centre[0], centre[1], r, end)
    large = 1 if end - start > 180 else 0
    return f"M{f(p0[0])} {f(p0[1])}A{f(r)} {f(r)} 0 {large} 1 {f(p1[0])} {f(p1[1])}"


def distance_to_line(point, line):
    (x1, y1), (x2, y2) = line
    dx, dy = x2 - x1, y2 - y1
    return abs((point[0] - x1) * dy - (point[1] - y1) * dx) / math.hypot(dx, dy)


def arc_points(cx, cy, r, start, end, step=3.0):
    points = []
    angle = start
    while angle < end:
        points.append(on_circle(cx, cy, r, angle))
        angle += step
    points.append(on_circle(cx, cy, r, end))
    return points


def cut(points, line, reach):
    """The runs of a centreline that sit outside `reach` of a line.

    A gap has to be *absent* ink rather than erased ink: a shape wound the other
    way only subtracts where the mark is filled, and fills everywhere else.  So
    the disarmed marks leave their crossings out instead of punching them.
    """
    runs, run = [], []

    for point in points:
        if distance_to_line(point, line) <= reach:
            if len(run) > 1:
                runs.append(run)
            run = []
        else:
            run.append(point)

    if len(run) > 1:
        runs.append(run)

    return runs


def slashed_mark(points, line, weight=W, gap=1.5):
    return "".join(polyline(run, weight) for run in cut(points, line, gap))


# --------------------------------------------------------------------------
# The marks
# --------------------------------------------------------------------------

def speaker(waves=0):
    """The cone and box every audio mark shares, then its own waves."""
    out = rrect(1.35, 5.95, 4.35, 10.05, 0.55)
    out += rpoly([(4.1, 5.95), (7.45, 3.05), (7.45, 12.95), (4.1, 10.05)], 0.75)
    for index in range(waves):
        radius = 2.9 + index * 1.8
        out += arc(7.55, 8.0, radius, -52, 52, 1.3)
    return out


def audio(waves):
    return speaker(waves)


def audio_muted():
    return speaker(0) + capsule(9.75, 6.35, 13.05, 9.65, 1.35) + capsule(
        13.05, 6.35, 9.75, 9.65, 1.35
    )


def battery(level):
    # The cap rides on the body, so the pair's ink box is what sits on the grid.
    out = rrect_ring(1.15, 4.55, 12.35, 11.45, 2.0, 1.3)
    out += capsule(13.25, 8.0, 14.35, 8.0, 1.7)
    if level > 0:
        right = 2.55 + (10.0 - 2.55) * level
        radius = min(0.75, (right - 2.55) / 2.0)
        out += rrect(2.55, 5.95, right, 10.05, max(radius, 0.2))
    return moved(out, dx=-0.22)


def battery_charging():
    # A plug: two prongs, a barrel, a cord.  Bálkr's set has no bolt, so a
    # charging battery and a performance profile can never wear one mark.
    out = capsule(5.95, 1.85, 5.95, 3.9, 1.4)
    out += capsule(10.05, 1.85, 10.05, 3.9, 1.4)
    out += rrect_ring(4.05, 4.0, 11.95, 9.6, 1.8, 1.4)
    out += capsule(8.0, 9.6, 8.0, 14.15, 1.5)
    return out


def bluetooth():
    return polyline(BLUETOOTH_POINTS, 1.4)


BLUETOOTH_POINTS = [
    (4.9, 5.1),
    (11.1, 10.9),
    (8.0, 13.9),
    (8.0, 2.1),
    (11.1, 5.1),
    (4.9, 10.9),
]


def bluetooth_off():
    # The rune with its crossings left out and a slash laid across it.  The
    # slash leans off 45 degrees on purpose: the rune's own diagonals are
    # exactly diagonal, and a slash along one of them would read as a stroke of
    # the mark rather than as a slash.
    line = ((3.15, 2.05), (12.85, 13.95))
    out = slashed_mark(BLUETOOTH_POINTS, line, 1.4, 1.55)
    out += capsule(line[0][0], line[0][1], line[1][0], line[1][1], 1.45)
    return out


def camera():
    out = rrect_ring(1.25, 4.35, 14.75, 12.85, 2.2, 1.4)
    out += rrect(5.45, 2.75, 9.75, 5.2, 1.0)
    out += ring(8.0, 8.6, 2.35, 1.4)
    return moved(out, dy=0.2)


def capture():
    out = polyline([(2.0, 6.4), (2.0, 3.1), (5.3, 3.1)], 1.5)
    out += polyline([(10.7, 3.1), (14.0, 3.1), (14.0, 6.4)], 1.5)
    out += polyline([(14.0, 9.6), (14.0, 12.9), (10.7, 12.9)], 1.5)
    out += polyline([(5.3, 12.9), (2.0, 12.9), (2.0, 9.6)], 1.5)
    out += ring(8.0, 8.0, 2.1, 1.35)
    return out


def cava():
    baseline = 12.2
    out = ""
    for index, top in enumerate([6.3, 3.8, 8.0, 5.0]):
        x = 3.05 + index * 3.3
        out += capsule(x, top, x, baseline, 1.8)
    return out


def chevron(turn):
    """The three points of a chevron, rotated by `turn` quarter turns."""
    points = [(4.3, 6.2), (8.0, 9.9), (11.7, 6.2)]
    for _ in range(turn):
        points = [(16.0 - y, x) for x, y in points]
    return polyline(points, 1.5)


def clipboard():
    out = rrect_ring(2.9, 2.9, 13.1, 13.4, 2.0, 1.4)
    out += rrect(5.85, 1.35, 10.15, 4.15, 1.15)
    return moved(out, dy=0.62)


def clock():
    out = ring(8.0, 8.0, 6.15, 1.4)
    out += polyline([(8.0, 4.35), (8.0, 8.0), (10.5, 9.7)], 1.4)
    return out


def cpu():
    out = rrect_ring(3.0, 3.0, 13.0, 13.0, 2.2, 1.4)
    out += rrect_ring(5.95, 5.95, 10.05, 10.05, 1.0, 1.0)
    for x in (5.5, 10.5):
        out += capsule(x, 1.5, x, 3.0, 1.4)
        out += capsule(x, 13.0, x, 14.5, 1.4)
    for y in (5.5, 10.5):
        out += capsule(1.5, y, 3.0, y, 1.4)
        out += capsule(13.0, y, 14.5, y, 1.4)
    return out


def disk():
    out = rrect_ring(1.2, 3.9, 14.8, 12.1, 2.2, 1.4)
    out += capsule(3.0, 9.2, 13.0, 9.2, 1.2)
    out += disc(4.35, 10.75, 0.7)
    out += disc(6.7, 10.75, 0.7)
    return out


def gamemode():
    out = rrect_ring(1.1, 4.55, 14.9, 11.75, 2.7, 1.4)
    out += capsule(3.9, 8.15, 6.3, 8.15, 1.4)
    out += capsule(5.1, 6.95, 5.1, 9.35, 1.4)
    out += disc(10.5, 7.15, 0.8)
    out += disc(12.2, 9.25, 0.8)
    return out


def gps():
    out = disc(8.0, 6.2, 4.5)
    out += rpoly([(4.55, 8.8), (11.45, 8.8), (8.0, 13.9)], 0.6)
    out += disc(8.0, 6.2, 1.85, -1)
    return moved(out, dy=0.38)


def home():
    out = polyline([(2.25, 7.85), (8.0, 2.85), (13.75, 7.85)], 1.55)
    out += polyline([(4.35, 9.3), (4.35, 13.35), (11.65, 13.35), (11.65, 9.3)], 1.4)
    out += capsule(8.0, 13.35, 8.0, 10.4, 1.4)
    return out


def inhibit():
    out = rrect_ring(3.4, 5.5, 11.7, 13.2, 1.9, 1.35)
    out += arc(11.7, 9.5, 2.15, -90, 90, 1.2)
    out += capsule(6.2, 2.1, 6.2, 3.7, 1.1)
    out += capsule(8.9, 1.6, 8.9, 3.7, 1.1)
    return moved(out, dx=-0.97, dy=0.91)


def jack():
    # A quarter-inch plug seen from the side: tapered tip, two sleeve rings, the
    # barrel, and the cord leaving it.
    out = rpoly([(1.5, 8.0), (3.3, 6.55), (3.3, 9.45)], 0.35)
    out += capsule(4.35, 6.5, 4.35, 9.5, 1.3)
    out += capsule(5.75, 6.5, 5.75, 9.5, 1.3)
    out += rrect_ring(6.6, 5.5, 11.75, 10.5, 1.6, 1.35)
    out += capsule(11.75, 8.0, 14.1, 8.0, 1.4)
    return out


def language():
    out = ring(8.0, 8.0, 6.15, 1.35)
    out += capsule(2.7, 8.0, 13.3, 8.0, 1.2)
    out += ellipse_ring(8.0, 8.0, 2.8, 6.15, 1.2)
    return out


def lock():
    out = arc(8.0, 5.8, 2.45, 180, 360, 1.5)
    out += capsule(5.55, 5.8, 5.55, 8.0, 1.5)
    out += capsule(10.45, 5.8, 10.45, 8.0, 1.5)
    out += rrect(3.2, 7.4, 12.8, 13.6, 2.1)
    out += capsule(8.0, 9.5, 8.0, 11.9, 1.5, -1)
    return out


def log_out():
    out = polyline(
        [(8.9, 2.6), (4.5, 2.6), (2.6, 4.5), (2.6, 11.5), (4.5, 13.4), (8.9, 13.4)],
        1.4,
    )
    out += capsule(7.2, 8.0, 13.4, 8.0, 1.5)
    out += polyline([(10.6, 5.3), (13.4, 8.0), (10.6, 10.7)], 1.5)
    return out


def memory():
    # A memory module: its outline with the key notch in the contact edge.
    out = polyline(
        [
            (2.3, 4.5),
            (13.7, 4.5),
            (13.7, 10.5),
            (9.15, 10.5),
            (9.15, 9.4),
            (6.85, 9.4),
            (6.85, 10.5),
            (2.3, 10.5),
            (2.3, 4.5),
        ],
        1.4,
    )
    return moved(out, dy=0.5)


def microphone():
    out = rrect(6.1, 1.4, 9.9, 9.2, 1.9)
    out += arc(8.0, 7.0, 4.1, 0, 180, 1.4)
    out += capsule(8.0, 11.1, 8.0, 14.35, 1.4)
    return out


def monitor():
    out = rrect_ring(1.3, 2.6, 14.7, 11.15, 1.9, 1.4)
    out += capsule(8.0, 11.15, 8.0, 13.3, 1.4)
    out += capsule(5.2, 13.3, 10.8, 13.3, 1.4)
    out += polyline(
        [(3.7, 8.3), (5.6, 8.3), (6.6, 5.6), (8.0, 10.3), (9.2, 7.2), (10.2, 8.3), (12.3, 8.3)],
        1.2,
    )
    return out


def mpd():
    out = disc(5.5, 11.3, 1.85)
    out += capsule(7.35, 11.3, 7.35, 3.0, 1.4)
    out += polyline([(7.35, 3.6), (11.5, 4.9), (11.5, 8.0)], 1.4)
    return out


def mpris_play():
    return rpoly([(5.3, 3.6), (12.4, 8.0), (5.3, 12.4)], 0.8)


def mpris_pause():
    return capsule(5.9, 4.1, 5.9, 11.9, 2.0) + capsule(10.1, 4.1, 10.1, 11.9, 2.0)


def mpris_stop():
    return rrect(4.6, 4.6, 11.4, 11.4, 1.6)


def mpris_next():
    return rpoly([(4.3, 4.2), (9.9, 8.0), (4.3, 11.8)], 0.7) + capsule(
        11.7, 4.2, 11.7, 11.8, 1.6
    )


def mpris_previous():
    return rpoly([(11.7, 4.2), (6.1, 8.0), (11.7, 11.8)], 0.7) + capsule(
        4.3, 4.2, 4.3, 11.8, 1.6
    )


def night_light():
    # A sun setting behind the horizon: the bar's night light, drawn apart from
    # the brightness sun (which keeps its rays all the way round) and from the
    # crescent that means sleep.
    out = capsule(1.9, 11.4, 14.1, 11.4, 1.45)
    out += arc(8.0, 11.4, 3.15, 180, 360, 1.45)
    out += capsule(8.0, 6.9, 8.0, 5.35, 1.35)
    for angle in (225.0, 315.0):
        inner = on_circle(8.0, 11.4, 4.55, angle)
        outer = on_circle(8.0, 11.4, 6.05, angle)
        out += capsule(inner[0], inner[1], outer[0], outer[1], 1.35)
    return moved(out, dy=-0.41)


def notifications():
    out = arc(8.0, 7.5, 3.65, 180, 360, 1.4)
    out += capsule(4.35, 7.5, 4.35, 10.3, 1.4)
    out += capsule(11.65, 7.5, 11.65, 10.3, 1.4)
    out += capsule(3.2, 11.25, 12.8, 11.25, 1.4)
    out += disc(8.0, 12.95, 0.95)
    return moved(out, dy=-0.5)


def palette():
    out = disc(8.0, 8.0, 6.2)
    out += disc(5.35, 6.3, 1.0, -1)
    out += disc(8.0, 4.75, 1.0, -1)
    out += disc(10.65, 6.3, 1.0, -1)
    out += disc(11.3, 11.2, 1.5, -1)
    return out


def power_balanced():
    out = ring(8.0, 8.0, 5.9, 1.4)
    out += (
        f"M{f(2.75)} {f(8.0)}"
        f"A{f(5.25)} {f(5.25)} 0 0 1 {f(13.25)} {f(8.0)}Z"
    )
    return out


def power_performance():
    out = rpoly([(8.0, 1.35), (10.5, 5.6), (10.5, 10.2), (5.5, 10.2), (5.5, 5.6)], 1.2)
    out += rpoly([(5.5, 6.4), (2.45, 11.1), (5.5, 10.9)], 0.3)
    out += rpoly([(10.5, 6.4), (13.55, 11.1), (10.5, 10.9)], 0.3)
    out += rpoly([(6.6, 10.8), (8.0, 14.4), (9.4, 10.8)], 0.3)
    out += disc(8.0, 5.15, 1.5, -1)
    return out


def power_saver():
    leaf = (
        f"M{f(3.15)} {f(12.85)}"
        f"A{f(9.5)} {f(9.5)} 0 0 1 {f(12.85)} {f(3.15)}"
        f"A{f(9.5)} {f(9.5)} 0 0 1 {f(3.15)} {f(12.85)}Z"
    )
    leaf += capsule(5.2, 10.8, 9.9, 6.1, 1.15, -1)
    leaf += capsule(3.15, 12.85, 2.2, 13.8, 1.3)
    return moved(leaf, dx=0.84, dy=-0.88)


def restart():
    # A clockwise ring with a gap at the top right and an arrowhead closing it.
    out = arc(8.0, 8.0, 5.35, 25, 298, 1.45)
    end = on_circle(8.0, 8.0, 5.35, 298)
    tangent = unit(-math.sin(math.radians(298)), math.cos(math.radians(298)))
    normal = (tangent[1], -tangent[0])
    tip = (end[0] + tangent[0] * 0.6, end[1] + tangent[1] * 0.6)
    out += rpoly(
        [
            tip,
            (tip[0] - tangent[0] * 2.5 + normal[0] * 1.8, tip[1] - tangent[1] * 2.5 + normal[1] * 1.8),
            (tip[0] - tangent[0] * 2.5 - normal[0] * 1.8, tip[1] - tangent[1] * 2.5 - normal[1] * 1.8),
        ],
        0.4,
    )
    return moved(out, dx=0.25, dy=0.38)


def screen_share():
    out = rrect_ring(1.25, 3.2, 14.75, 11.5, 1.9, 1.4)
    out += disc(4.85, 9.6, 1.0)
    out += arc(4.85, 9.6, 2.45, 270, 360, 1.05)
    out += arc(4.85, 9.6, 3.95, 270, 360, 1.05)
    return moved(out, dy=0.66)


def search():
    return ring(7.05, 7.05, 4.2, 1.6) + capsule(10.15, 10.15, 13.5, 13.5, 1.7)


def settings():
    out = ""
    for y, knob in ((4.55, 10.3), (8.0, 5.7), (11.45, 9.5)):
        out += capsule(1.8, y, 14.2, y, 1.3)
        out += ring(knob, y, 1.85, 1.35)
    return out


def shut_down():
    out = arc(8.0, 8.0, 5.55, 290, 610, 1.5)
    out += capsule(8.0, 2.1, 8.0, 8.6, 1.5)
    return out


def sleep():
    return crescent((8.0, 8.0), 6.1, (11.9, 5.3), 5.5)


def software():
    out = rrect_ring(2.9, 5.9, 13.1, 13.9, 2.1, 1.4)
    out += arc(8.0, 5.9, 2.35, 180, 360, 1.4)
    out += capsule(5.65, 5.9, 5.65, 4.5, 1.4)
    out += capsule(10.35, 5.9, 10.35, 4.5, 1.4)
    return moved(out, dy=-0.34)


def start():
    # Four keys on one rhythm.  This is the one mark that is deliberately solid:
    # it is the bar's own button, so it carries its weight rather than the set's.
    out = ""
    for x0, y0 in ((1.4, 1.4), (9.1, 1.4), (1.4, 9.1), (9.1, 9.1)):
        out += rrect(x0, y0, x0 + 5.5, y0 + 5.5, 1.6)
    return out


def system_settings():
    # A gear: a body with wide teeth, and a hole big enough to read at 16 px.
    out = disc(8.0, 8.0, 4.35)
    for index in range(8):
        angle = index * 45.0 + 22.5
        inner = on_circle(8.0, 8.0, 3.6, angle)
        outer = on_circle(8.0, 8.0, 5.85, angle)
        out += capsule(inner[0], inner[1], outer[0], outer[1], 2.2)
    out += disc(8.0, 8.0, 2.3, -1)
    return out


def temperature():
    out = rrect_ring(6.15, 1.4, 9.85, 10.5, 1.85, 1.35)
    out += disc(8.0, 11.85, 2.85)
    out += capsule(8.0, 7.0, 8.0, 12.0, 1.75)
    return out


def terminal():
    out = rrect_ring(1.3, 2.6, 14.7, 13.4, 2.0, 1.4)
    out += polyline([(4.35, 6.1), (7.0, 8.15), (4.35, 10.2)], 1.3)
    out += capsule(8.7, 10.35, 11.7, 10.35, 1.3)
    return out


def wallpaper():
    out = rrect_ring(1.3, 3.0, 14.7, 13.0, 2.0, 1.4)
    out += disc(5.35, 6.55, 1.15)
    out += polyline(
        [(3.65, 11.4), (6.6, 8.5), (8.9, 10.8), (10.7, 9.0), (12.4, 10.7)], 1.25
    )
    return out


def warning():
    out = rpoly_rim([(8.0, 1.85), (14.55, 13.7), (1.45, 13.7)], 1.3, 1.4)
    out += capsule(8.0, 6.4, 8.0, 9.9, 1.45)
    out += disc(8.0, 11.85, 0.8)
    return out


def widgets():
    out = rrect_ring(1.4, 2.5, 7.1, 13.5, 1.8, 1.4)
    out += rrect_ring(9.1, 2.5, 14.6, 6.9, 1.5, 1.4)
    out += rrect_ring(9.1, 9.1, 14.6, 13.5, 1.5, 1.4)
    return out


def ethernet():
    # An RJ45 socket: the jack, its clip, three contacts and the latch notch.
    out = rrect_ring(1.8, 3.0, 14.2, 12.8, 1.6, 1.4)
    out += rrect(5.8, 1.2, 10.2, 3.8, 0.6)
    for x in (5.0, 8.0, 11.0):
        out += capsule(x, 6.0, x, 10.2, 1.0)
    out += rrect(6.6, 11.0, 9.4, 12.6, 0.4, -1)
    return out


def wwan():
    out = ""
    for index, top in enumerate([9.3, 7.3, 5.3, 3.3]):
        x = 3.35 + index * 3.1
        out += capsule(x, top, x, 13.0, 1.8)
    return out


def wifi(level):
    out = disc(8.0, 11.9, 1.45)
    for index in range(level):
        radius = 3.9 + index * 2.4
        out += arc(8.0, 11.9, radius, 225, 315, 1.4)
    return out


def wifi_off():
    # The fan with the crossings left out and a slash laid across it.
    line = ((2.55, 2.55), (13.45, 13.45))
    out = disc(8.0, 11.9, 1.45)
    for index in range(3):
        radius = 3.9 + index * 2.4
        out += slashed_mark(
            arc_points(8.0, 11.9, radius, 225, 315), line, 1.4, 1.5
        )
    out += capsule(line[0][0], line[0][1], line[1][0], line[1][1], 1.45)
    return out


MARKS = {
    "balkr-about-symbolic": lambda: ring(8.0, 8.0, 6.15, 1.4)
    + disc(8.0, 4.75, 0.85)
    + capsule(8.0, 7.0, 8.0, 11.3, 1.4),
    "balkr-audio-0-symbolic": lambda: audio(0),
    "balkr-audio-1-symbolic": lambda: audio(1),
    "balkr-audio-2-symbolic": lambda: audio(2),
    "balkr-audio-3-symbolic": lambda: audio(3),
    "balkr-audio-muted-symbolic": audio_muted,
    "balkr-backlight-symbolic": lambda: disc(8.0, 8.0, 2.75)
    + "".join(
        capsule(
            *on_circle(8.0, 8.0, 4.55, angle), *on_circle(8.0, 8.0, 6.35, angle), 1.4
        )
        for angle in range(0, 360, 45)
    ),
    "balkr-battery-0-symbolic": lambda: battery(0.0),
    "balkr-battery-25-symbolic": lambda: battery(0.25),
    "balkr-battery-50-symbolic": lambda: battery(0.5),
    "balkr-battery-75-symbolic": lambda: battery(0.75),
    "balkr-battery-100-symbolic": lambda: battery(1.0),
    "balkr-battery-charging-symbolic": battery_charging,
    "balkr-bluetooth-symbolic": bluetooth,
    "balkr-bluetooth-off-symbolic": bluetooth_off,
    "balkr-camera-symbolic": camera,
    "balkr-caps-lock-symbolic": lambda: polyline([(4.55, 7.9), (8.0, 4.5), (11.45, 7.9)], 1.4)
    + capsule(4.55, 11.3, 11.45, 11.3, 1.4),
    "balkr-capture-symbolic": capture,
    "balkr-cava-symbolic": cava,
    "balkr-chevron-down-symbolic": lambda: chevron(0),
    "balkr-chevron-left-symbolic": lambda: chevron(1),
    "balkr-chevron-up-symbolic": lambda: chevron(2),
    "balkr-chevron-right-symbolic": lambda: chevron(3),
    "balkr-clipboard-symbolic": clipboard,
    "balkr-clock-symbolic": clock,
    "balkr-cpu-symbolic": cpu,
    "balkr-disk-symbolic": disk,
    "balkr-gamemode-symbolic": gamemode,
    "balkr-gps-symbolic": gps,
    "balkr-home-symbolic": home,
    "balkr-inhibit-symbolic": inhibit,
    "balkr-jack-symbolic": jack,
    "balkr-language-symbolic": language,
    "balkr-lock-symbolic": lock,
    "balkr-log-out-symbolic": log_out,
    "balkr-memory-symbolic": memory,
    "balkr-microphone-symbolic": microphone,
    "balkr-monitor-symbolic": monitor,
    "balkr-mpd-symbolic": mpd,
    "balkr-mpris-next-symbolic": mpris_next,
    "balkr-mpris-pause-symbolic": mpris_pause,
    "balkr-mpris-play-symbolic": mpris_play,
    "balkr-mpris-previous-symbolic": mpris_previous,
    "balkr-mpris-stop-symbolic": mpris_stop,
    "balkr-night-light-symbolic": night_light,
    "balkr-notifications-symbolic": notifications,
    "balkr-palette-symbolic": palette,
    "balkr-power-profile-balanced-symbolic": power_balanced,
    "balkr-power-profile-performance-symbolic": power_performance,
    "balkr-power-profile-saver-symbolic": power_saver,
    "balkr-restart-symbolic": restart,
    "balkr-screen-share-symbolic": screen_share,
    "balkr-search-symbolic": search,
    "balkr-settings-symbolic": settings,
    "balkr-shut-down-symbolic": shut_down,
    "balkr-sleep-symbolic": sleep,
    "balkr-software-symbolic": software,
    "balkr-start-symbolic": start,
    "balkr-system-settings-symbolic": system_settings,
    "balkr-temperature-symbolic": temperature,
    "balkr-terminal-symbolic": terminal,
    "balkr-wallpaper-symbolic": wallpaper,
    "balkr-warning-symbolic": warning,
    "balkr-widgets-symbolic": widgets,
    "balkr-wifi-1-symbolic": lambda: wifi(1),
    "balkr-ethernet-symbolic": ethernet,
    "balkr-wifi-2-symbolic": lambda: wifi(2),
    "balkr-wifi-3-symbolic": lambda: wifi(3),
    "balkr-wifi-off-symbolic": wifi_off,
    "balkr-wwan-symbolic": wwan,
}


def points(d):
    """Every point a path paints, for the grid and centring checks below."""
    found = []
    number = ""
    command = None
    values = []
    for character in d:
        if character.isalpha():
            if number:
                values.append(float(number))
                number = ""
            if command:
                found.extend(ends(command, values))
            command, values = character, []
        elif character in "0123456789.-":
            number += character
        elif number:
            values.append(float(number))
            number = ""
    if number:
        values.append(float(number))
    if command:
        found.extend(ends(command, values))
    return found


def ends(command, values):
    if command in ("M", "L"):
        return [
            (values[index], values[index + 1])
            for index in range(0, len(values) - 1, 2)
        ]
    if command == "A":
        return [
            (block[5], block[6])
            for block in (values[index : index + 7] for index in range(0, len(values) - 6, 7))
        ]
    return []


def report():
    """The grid check the Rust test also makes: every painted point inside the
    half-unit margin.  It says nothing about centring -- an arc's extent is not
    one of its endpoints, so this reader cannot see a mark's real ink."""
    trouble = 0

    for name in sorted(MARKS):
        coordinates = points(artwork(name))

        for x, y in coordinates:
            if not (0.5 <= x <= 15.5 and 0.5 <= y <= 15.5):
                trouble += 1
                print(f"{name}: paints ({x:.2f}, {y:.2f}) outside the margin")
                break

    return trouble


def artwork(name):
    return MARKS[name]()


def write(directory):
    os.makedirs(directory, exist_ok=True)

    for name in sorted(MARKS):
        path = os.path.join(directory, f"{name}.svg")
        svg = (
            '<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"'
            ' viewBox="0 0 16 16"><g fill="#2e3436"><path d="'
            + artwork(name)
            + '"/></g></svg>\n'
        )

        with open(path, "w", encoding="utf-8") as handle:
            handle.write(svg)

    print(f"{len(MARKS)} marks -> {directory}")


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "--check":
        raise SystemExit(1 if report() else 0)

    write(sys.argv[1] if len(sys.argv) > 1 else "icons")
    report()
