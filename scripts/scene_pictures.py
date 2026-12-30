"""The picture of each ready-made lighting look: `python scripts/scene_pictures.py crates/rigsapp-gui/scenes`.
They are all drawn by this file: change it, never the pictures.
{0}..{7}: the colours of the look, put in by the window, so that a look the user changed shows theirs."""
import math, os, random, sys
OUT = sys.argv[1] if len(sys.argv) > 1 else "."
W, H = 240, 180
INK = "#05060B"
S = {}

def n(v): return f"{v:.1f}".rstrip("0").rstrip(".")
def pts(p): return " ".join(f"{n(x)} {n(y)}" for x, y in p)
def poly(p, fill, extra=""): return f'<path d="M{pts(p)}Z" fill="{fill}" {extra}/>'
def path(d, fill="none", extra=""): return f'<path d="{d}" fill="{fill}" {extra}/>'
def line(d, colour, w, extra=""): return f'<path d="{d}" fill="none" stroke="{colour}" stroke-width="{n(w)}" stroke-linecap="round" stroke-linejoin="round" {extra}/>'
def dot(x, y, r, fill, extra=""): return f'<circle cx="{n(x)}" cy="{n(y)}" r="{n(r)}" fill="{fill}" {extra}/>'
def oval(x, y, a, b, fill, extra=""): return f'<ellipse cx="{n(x)}" cy="{n(y)}" rx="{n(a)}" ry="{n(b)}" fill="{fill}" {extra}/>'
def box(x, y, w, h, fill, extra=""): return f'<rect x="{n(x)}" y="{n(y)}" width="{n(w)}" height="{n(h)}" fill="{fill}" {extra}/>'
def g(inner, extra=""): return f'<g {extra}>{inner}</g>'
def blur(inner, by, extra=""): return f'<g filter="url(#b{by})" {extra}>{inner}</g>'
def op(v): return f'opacity="{v}"'
def stops(s): return "".join(f'<stop offset="{a}" stop-color="{c}"' + (f' stop-opacity="{o[0]}"' if o else "") + "/>" for a, c, *o in s)
def down(i, *s): return f'<linearGradient id="{i}" x1="0" y1="0" x2="0" y2="1">{stops(s)}</linearGradient>'
def across(i, *s): return f'<linearGradient id="{i}">{stops(s)}</linearGradient>'
def around(i, *s, at=""): return f'<radialGradient id="{i}" {at}>{stops(s)}</radialGradient>'
def halo(i, c, o=1): return around(i, (0, c, o), (.35, c, o * .45), (1, c, 0))
def sky(): return box(0, 0, W, H, "url(#sky)")

def scene(name, defs, *body):
    inner = "".join(body)
    blurs = "".join(f'<filter id="b{b}" x="-60%" y="-60%" width="220%" height="220%"><feGaussianBlur stdDeviation="{b}"/></filter>'
                    for b in (1, 2, 3, 5, 9, 14) if f"#b{b})" in inner)
    S[name] = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}"><defs>{defs}{blurs}</defs>{inner}</svg>\n'

def stars(r, count, top=0, low=H, colour="#fff", big=1.0):
    return "".join(dot(r.uniform(0, W), r.uniform(top, low), r.uniform(.35, 1) * big, colour, op(round(r.uniform(.3, .95), 2))) for _ in range(count))

def ridge(r, y, rough, step=12, low=H):
    x, p = -10, []
    while x <= W + 10:
        p.append((x, y + r.uniform(-rough, rough))); x += step
    return p + [(W + 10, low), (-10, low)]

def hill(y, waves, fill, extra=""):
    p = [(x, y + sum(a * math.sin(x / w + f) for a, w, f in waves)) for x in range(-6, W + 7, 6)]
    return poly(p + [(W + 6, H), (-6, H)], fill, extra)

def pine(x, base, h, fill, extra=""):
    w = h * .23
    left, right = [], []
    k = 6
    for i in range(k):
        t = (i + 1) / k
        y = base - h + h * .92 * t
        left += [(x - w * t, y), (x - w * t * .5, y - h * .028)]
        right += [(x + w * t, y), (x + w * t * .5, y - h * .028)]
    return poly([(x, base - h)] + left[:-1] + [(x - 1, base - h * .08), (x - 1, base), (x + 1, base), (x + 1, base - h * .08)] + right[:-1][::-1], fill, extra)

def bare(r, x, y, length, angle, w, colour, depth=5):
    """A tree without leaves."""
    x2, y2 = x + math.cos(angle) * length, y + math.sin(angle) * length
    mx, my = (x + x2) / 2 + r.uniform(-1, 1) * length * .08, (y + y2) / 2
    out = line(f"M{n(x)} {n(y)}Q{n(mx)} {n(my)} {n(x2)} {n(y2)}", colour, w)
    if depth:
        for s in (-1, 1):
            out += bare(r, x2, y2, length * r.uniform(.62, .8), angle + s * r.uniform(.25, .6), w * .64, colour, depth - 1)
    return out

def bolt(r, x, y, x2, y2, rough, k=9):
    p = [(x, y)]
    for i in range(1, k):
        t = i / k
        p.append((x + (x2 - x) * t + r.uniform(-rough, rough), y + (y2 - y) * (t + r.uniform(-.03, .03))))
    return p + [(x2, y2)]

def lightning(p, colour, core="#fff", w=2.2):
    d = "M" + pts(p)
    return blur(line(d, colour, w * 5), 5, op(.75)) + blur(line(d, colour, w * 2), 2) + line(d, core, w)

def flame(x, base, w, h, lean=0):
    """One tongue of fire, its tip to one side."""
    f = lambda a, b: f"{n(x + a * w)} {n(base - b * h)}"
    return (f"M{f(0, 0)}C{f(-.62, 0)} {f(-.62, .33)} {f(-.36, .52)}C{f(-.24, .62)} {f(-.26, .72)} {f(-.3, .8)}"
            f"C{f(-.1, .74)} {f(-.06, .84)} {f(lean, 1)}C{f(.1 + lean * .4, .8)} {f(.34, .72)} {f(.3, .52)}"
            f"C{f(.4, .56)} {f(.42, .62)} {f(.42, .66)}C{f(.62, .4)} {f(.58, 0)} {f(0, 0)}Z")

def sparks(r, count, x, spread, low, high, colours):
    return "".join(dot(x + r.gauss(0, spread), r.uniform(high, low), r.uniform(.5, 1.5), r.choice(colours), op(round(r.uniform(.5, 1), 2))) for _ in range(count))

def city(r, base, low, high, fill, step=(9, 20), windows=None, glow=.8):
    x, out, lit = -4, "", ""
    while x < W + 4:
        w, h = r.uniform(*step), r.uniform(low, high)
        out += box(x, base - h, w + .6, h + 60, fill)
        if r.random() < .3: out += box(x + w / 2 - .4, base - h - r.uniform(4, 11), .9, 12, fill)
        if windows:
            for wy in range(int(base - h) + 4, int(base) - 2, 5):
                for wx in range(int(x) + 2, int(x + w) - 2, 4):
                    if r.random() < .33: lit += box(wx, wy, 1.7, 2.1, r.choice(windows), op(round(r.uniform(.4, glow), 2)))
        x += w
    return out + lit

# --------------------------------------------------------------------------- the thirty

def red_night():
    r = random.Random(4)
    back = "".join(pine(x + r.uniform(-4, 4), 142 + r.uniform(-2, 3), r.uniform(44, 74) * (.62 if 88 < x < 150 else 1), "{1}") for x in range(0, 250, 13))
    mid = "".join(pine(x + r.uniform(-4, 4), 162, r.uniform(66, 104), "{0}") for x in list(range(-6, 82, 15)) + list(range(162, 256, 15)))
    front = "".join(pine(x, 186, h, "#0B0002") for x, h in ((4, 170), (34, 126), (58, 84), (186, 80), (208, 130), (238, 176)))
    road = path("M117 140C124 148 104 156 92 184H164C152 160 130 150 122 140Z", "{3}", op(.5))
    scene("red-night", down("sky", (0, "{0}"), (.45, "{1}"), (.8, "{3}")) + halo("sun", "{3}") + down("mist", (0, "{3}", 0), (.6, "{3}", .6), (1, "{2}", 0)) + down("floor", (0, "{2}"), (1, "{0}")),
          sky(), oval(119, 88, 120, 82, "url(#sun)"), blur(dot(119, 66, 25, "#fff"), 9, op(.6)), dot(119, 66, 18, "#fff", op(.95)),
          back, box(0, 98, W, 50, "url(#mist)"), hill(143, [(3, 30, 0)], "url(#floor)"), road, mid, front)

def rift():
    r = random.Random(11)
    crack = [(126, -4), (117, 20), (128, 38), (114, 62), (125, 84), (110, 106), (121, 128), (108, 150), (116, 186)]
    wide = [2, 5, 7, 11, 13, 11, 8, 5, 2]
    shape = [(x - w, y) for (x, y), w in zip(crack, wide)] + [(x + w * .8, y + 3) for (x, y), w in list(zip(crack, wide))[::-1]]
    core = [(x - w * .35, y) for (x, y), w in zip(crack, wide)] + [(x + w * .3, y + 3) for (x, y), w in list(zip(crack, wide))[::-1]]
    veins = ""
    for x, y, tx, ty in ((114, 62, 62, 40), (125, 84, 186, 66), (110, 106, 50, 122), (121, 128, 178, 146), (128, 38, 164, 16)):
        veins += line("M" + pts(bolt(r, x, y, tx, ty, 6, 6)), "{3}", 1.5)
    clouds = "".join(oval(r.uniform(0, W), r.uniform(0, H), r.uniform(26, 60), r.uniform(9, 24), r.choice(["{2}", "{1}", "{1}"]), op(.75)) for _ in range(22))
    ground = poly(ridge(r, 152, 5, 9), INK)
    man = path("M114 156l1.5-12h-1.8l1-9c.2-2 5.4-2 5.6 0l1 9h-1.8l1.5 12h-2.8l-.8-9-.7 9Z", INK) + dot(117.6, 130, 2.6, INK)
    dust = "".join(dot(r.uniform(0, W), r.uniform(0, 150), r.uniform(.5, 1.6), "#fff" if r.random() < .5 else "{3}", op(round(r.uniform(.25, .8), 2))) for _ in range(46))
    scene("rift", down("sky", (0, "{0}"), (.6, "{1}"), (1, "{2}")) + halo("glow", "{3}"),
          sky(), blur(clouds, 9), oval(118, 88, 96, 104, "url(#glow)"), blur(veins, 2), veins,
          blur(poly(shape, "{3}"), 5), poly(shape, "{3}"), blur(poly(core, "#fff"), 1, op(.95)), ground, man, dust)

def code():
    r = random.Random(3)
    # Signs of nobody's writing.
    forms = ["M0 0H1M.5 0V1", "M0 .1H1L.2 1", "M.1 0V1M.1 .5H.9", "M0 0H1V1", "M.1 0V.5M.8 0C.9 .6 .6 .9 .2 1", "M0 .3H1M.5 0C.6 .6 .4 .9 .1 1", "M0 0H1V1H0Z", "M0 .2H1M0 .6H1M.5 .2V1", "M.2 0L0 .4H1C.9 .8 .6 1 .3 1", "M.5 0V1M0 .4L1 .3", "M0 0H.9L.4 .5M.4 .3V1", "M0 .5H1", "M.1 .1L.4 .4M.9 .1C.9 .6 .6 .9 .1 1", "M.2 0V.8H.9", "M0 .1H.9C.8 .5 .5 .8 .1 1M.5 .5L1 1"]
    defs = "".join(f'<path id="s{i}" d="{d}"/>' for i, d in enumerate(forms))
    def fall(columns, s, dim):
        out, heads = "", ""
        for x in columns:
            head, long = r.uniform(40, 200), r.randint(10, 19)
            sign = lambda y, c, o: f'<use href="#s{r.randrange(len(forms))}" transform="translate({n(x)} {n(y)}) scale({s} {n(s * 1.15)})" stroke="{c}" opacity="{round(o, 2)}"/>'
            for i in range(1, long):
                y = head - i * s * 1.6
                if -s < y < H: out += sign(y, "{1}" if i < 5 else "{2}", dim * (1 - i / long))
            heads += sign(head, "#fff", dim)
        return g(out, 'fill="none" stroke-width=".150"'), g(heads, 'fill="none" stroke-width=".170"')
    far, fh = fall(range(4, 240, 13), 6, .5)
    near, nh = fall([7, 32, 57, 84, 110, 137, 164, 190, 216], 13, 1)
    scene("code", around("sky", (0, "{2}", .45), (1, "{0}", 1), at='r=".75"') + defs,
          box(0, 0, W, H, "{0}"), sky(), blur(far + fh, 1), blur(near + nh, 3, op(.75)), near, nh)

def embers():
    r = random.Random(8)
    fire = lambda k, c: "".join(path(flame(120 + dx * k, 150, w * k, h * k, l), c) for dx, w, h, l in ((-27, 46, 74, -.3), (28, 48, 82, .28), (0, 70, 122, .06)))
    logs = "".join(g(f'<rect x="-46" y="-6.500" width="92" height="13" rx="6.500" fill="#1A0B08"/><rect x="-44" y="-6" width="88" height="2.500" rx="1.200" fill="{{2}}" opacity=".7"/><circle cx="43" cy="0" r="5" fill="{{1}}"/>', f'transform="translate({x} {y}) rotate({a})"') for x, y, a in ((112, 152, 14), (130, 152, -15)))
    trees = "".join(pine(x, 156, h, "#0A0304") for x, h in ((6, 120), (32, 84), (54, 58), (190, 62), (212, 98), (238, 132)))
    scene("embers", down("sky", (0, "{0}"), (1, "{1}")) + halo("glow", "{2}", .95),
          sky(), oval(120, 118, 130, 104, "url(#glow)"), trees, box(0, 150, W, 34, "#0C0403"), oval(120, 158, 84, 9, "{2}", op(.45)),
          blur(fire(1.08, "{2}"), 5, op(.8)), fire(1, "{2}"), fire(.76, "{3}"), fire(.5, "{4}"), logs, sparks(r, 38, 120, 44, 110, 4, ["{3}", "{4}", "{2}"]))

def neon():
    r = random.Random(21)
    bars = "".join(box(60, 74 + i * 7.5, 120, 1.1 + i * .62, "{1}") for i in range(7))
    rays = "".join(f"M120 124L{x} 184" for x in range(-420, 661, 45)) + "".join(f"M0 {n(124 + 60 * (i / 8) ** 2)}H240" for i in range(1, 9))
    left = city(r, 124, 22, 74, "#0B0524", (8, 17), ["{0}", "{2}"], 1)
    mask = '<mask id="m"><rect width="240" height="180" fill="#fff"/><path d="M66 0H174V180H66Z" fill="#000"/></mask>'
    low = city(random.Random(2), 124, 7, 22, "#0B0524", (6, 12), ["{2}"], 1)
    scene("neon", down("sky", (0, "#0A0326"), (.45, "{1}"), (.7, "{0}")) + down("sun", (0, "#FFE27A"), (.5, "{0}"), (1, "{1}")) + halo("glow", "{0}", .9) + mask + down("floor", (0, "{3}"), (1, "#07021C")) +
          '<clipPath id="c"><circle cx="120" cy="84" r="42"/></clipPath>',
          sky(), stars(r, 30, 0, 50), dot(120, 88, 92, "url(#glow)"), dot(120, 84, 42, "url(#sun)"), g(bars, 'clip-path="url(#c)"'),
          g(left, 'mask="url(#m)"'), low, box(0, 124, W, 60, "url(#floor)"), blur(line(rays, "{2}", 1.6), 1), line(rays, "{2}", .7), line("M0 124H240", "#fff", 1), blur(line("M0 124H240", "{2}", 5), 3))

def aurora():
    r = random.Random(5)
    def curtain(y, a, h, i, f, o=1):
        out = ""
        for x in range(-12, 252, 4):
            low = y + a * math.sin(x / 34 + f) + a * .45 * math.sin(x / 13 + f * 2)
            tall = h * (.72 + .28 * math.sin(x / 17 + f)) * r.uniform(.86, 1.1)
            out += box(x, low - tall, 4.6, tall, f"url(#{i})", op(round(o * r.uniform(.72, 1), 2)))
        return out
    m1, m2 = ridge(r, 132, 12, 20), ridge(r, 147, 7, 15)
    trees = "".join(pine(x + r.uniform(-3, 3), 184, r.uniform(20, 40), INK) for x in range(0, 246, 10))
    scene("aurora", down("sky", (0, "{0}"), (1, "{1}")) + down("a", (0, "{4}", 0), (.3, "{3}", .45), (.82, "{2}", .95), (.93, "{2}", .8), (1, "{2}", 0)) + down("c", (0, "{4}", 0), (.6, "{4}", .8), (.9, "{3}", .8), (1, "{3}", 0)),
          sky(), box(0, 0, W, H, "{0}", op(.55)), stars(r, 60, 0, 112), blur(curtain(62, 11, 66, "c", 2.4), 3), blur(curtain(108, 15, 92, "a", .4), 2),
          poly(m1, "#0A1B26"), poly(m2, "#06121B"), trees)

def clouds(r, y, count, colour, low=14, high=30):
    return "".join(oval(r.uniform(-10, W + 10), y + r.uniform(-13, 9), r.uniform(low, high) * 1.35, r.uniform(low, high) * .72, colour) for _ in range(count))

def thunder():
    r = random.Random(14)
    main = [(136, 44), (118, 78), (133, 80), (106, 116), (121, 117), (98, 152)]
    side = [(118, 78), (92, 92), (86, 108), (68, 118)]
    rain = "".join(f"M{n(x)} {n(y)}l-3.5 12" for x, y in ((r.uniform(0, 250), r.uniform(48, 170)) for _ in range(60)))
    scene("thunder", down("sky", (0, "{0}"), (.6, "{2}"), (1, "{1}")) + halo("glow", "{3}", .9),
          sky(), oval(122, 70, 116, 82, "url(#glow)"), blur(clouds(r, 34, 16, "{2}"), 5), blur(clouds(r, 22, 22, "{1}"), 5), blur(clouds(r, 4, 18, "{0}"), 5),
          line(rain, "#fff", .7, op(.35)), lightning(side, "{3}", w=1.1), lightning(main, "{3}", w=2.8),
          hill(154, [(5, 32, 1), (2, 11, 0)], INK), "".join(pine(x, 160 + (x % 5), 16 + x % 13, INK) for x in range(4, 240, 11)))

def galaxy():
    r = random.Random(9)
    arms = [[], [], []]
    for arm in range(2):
        for i in range(150):
            t = i / 150
            a = arm * math.pi + t * 7.2 + r.gauss(0, .18)
            d = 7 + t * 104 + r.gauss(0, 4)
            arms[0 if t < .3 else 1 if t < .65 else 2].append(dot(math.cos(a) * d, math.sin(a) * d, r.uniform(1.6, 5.5) * (1.15 - t * .5), ("{4}", "{3}", "{2}")[0 if t < .22 else 1 if t < .58 else 2], op(round(.85 - t * .45, 2))))
    fine = "".join(dot(math.cos(a) * d, math.sin(a) * d, r.uniform(.4, 1.1), "#fff", op(.8)) for a, d in ((arm * math.pi + t * 7.2 + r.gauss(0, .22), 7 + t * 106 + r.gauss(0, 5)) for arm in (0, 1) for t in [r.random() for _ in range(75)]))
    tilt = 'transform="translate(122 88) rotate(-24) scale(1 .5)"'
    scene("galaxy", around("sky", (0, "{1}"), (1, "{0}"), at='r=".8"') + halo("core", "{4}") + halo("glow", "{2}", .9),
          sky(), stars(r, 90), blur(oval(196, 34, 44, 17, "{2}") + oval(34, 146, 48, 18, "{3}", op(.6)), 14, op(.7)),
          g(dot(0, 0, 122, "url(#glow)") + blur("".join(arms[2] + arms[1] + arms[0]), 3) + fine, tilt), g(dot(0, 0, 34, "url(#core)") + dot(0, 0, 9, "#fff", 'filter="url(#b3)"'), tilt),
          "".join(dot(x, y, 1.5, "#fff") + line(f"M{x - 6} {y}h12M{x} {y - 6}v12", "#fff", .5, op(.7)) for x, y in ((40, 40), (206, 128), (178, 22))))

def petal(s): return f"M0 0C{n(-s * .7)} {n(-s * .35)} {n(-s * .55)} {n(-s)} {n(-s * .12)} {n(-s)}L0 {n(-s * .86)}L{n(s * .12)} {n(-s)}C{n(s * .55)} {n(-s)} {n(s * .7)} {n(-s * .35)} 0 0Z"
def flower(x, y, s, turn, colour, heart, o=1):
    out = "".join(g(path(petal(s), colour), f'transform="rotate({72 * i})"') for i in range(5))
    veins = "".join(line(f"M0 0L{n(math.sin(a) * s * .42)} {n(-math.cos(a) * s * .42)}", heart, s * .05) + dot(math.sin(a) * s * .44, -math.cos(a) * s * .44, s * .07, heart) for a in [i * .628 for i in range(10)])
    return g(out + veins + dot(0, 0, s * .13, heart), f'transform="translate({x} {y}) rotate({turn})" opacity="{o}"')

def blossom():
    r = random.Random(6)
    branch = line("M250 26C206 40 190 34 160 56C136 72 108 66 70 88", "#2A1016", 6) + line("M176 46C160 30 146 26 124 24M146 63C134 84 136 96 122 112M104 74C92 62 78 58 62 58", "#2A1016", 3)
    far = "".join(dot(r.uniform(0, W), r.uniform(0, H), r.uniform(6, 17), r.choice(["{1}", "{2}", "{3}"]), op(round(r.uniform(.2, .5), 2))) for _ in range(24))
    f = "".join(flower(x, y, s, r.uniform(0, 72), c, h) for x, y, s, c, h in
                ((124, 22, 14, "{1}", "{3}"), (62, 57, 13, "{1}", "{3}"), (122, 112, 14, "{2}", "{3}"), (212, 36, 19, "{1}", "{3}"), (70, 88, 19, "{2}", "{3}"), (104, 72, 15, "{1}", "{3}"), (182, 42, 16, "{2}", "{3}"), (150, 62, 24, "{2}", "{3}")))
    fall = "".join(g(path(petal(r.uniform(6, 10)), r.choice(["{1}", "{2}"])), f'transform="translate({n(r.uniform(6, 234))} {n(r.uniform(96, 172))}) rotate({int(r.uniform(0, 360))}) scale(1 {n(r.uniform(.5, 1))})"') for _ in range(17))
    scene("blossom", down("sky", (0, "{0}"), (.55, "{3}"), (1, "{2}")), sky(), box(0, 0, W, H, "{0}", op(.35)), blur(far, 5), branch, f, fall)

def deep_sea():
    r = random.Random(12)
    rays = "".join(poly([(x, -6), (x + w, -6), (x + w * 2.6 + s, 176), (x - w * 1.4 + s, 176)], "url(#ray)", op(o)) for x, w, s, o in ((36, 12, -34, .5), (78, 20, -16, .7), (128, 14, 6, .55), (164, 22, 30, .6)))
    def jelly(x, y, s, o=1):
        legs = "".join(line(f"M{n(i * 5 - 15)} 2C{n(i * 5 - 21)} 20 {n(i * 5 - 8)} 30 {n(i * 5 - 17 + (i % 3) * 3)} {48 + (i * 7) % 17}", "{3}", 1.3, op(.75)) for i in range(7))
        frill = line("M-6 3C-12 16 0 22-5 38M5 3C11 16 0 24 6 40", "#fff", 3, op(.55))
        bell = path("M-22 3C-24-28 24-28 22 3C17-1 14 6 9 2C5-1 3 6-2 3C-7 0-9 6-13 2C-17-1-19 4-22 3Z", "url(#bell)") + path("M-13-7C-11-17 0-20 6-18C-2-16-7-12-8-6Z", "#fff", op(.6))
        return g(dot(0, -4, 44, "url(#glow)") + legs + frill + bell, f'transform="translate({x} {y}) scale({s}) rotate(9)" opacity="{o}"')
    fish = "".join(path(f"M{x} {y}c4-3.500 9-3.500 12 0l4-3v6l-4-3c-3 3.500-8 3.500-12 0Z", "{0}", op(.8)) for x, y in ((34, 64), (52, 58), (48, 72), (68, 66), (64, 78)))
    bed = hill(160, [(5, 26, 0), (3, 9, 2)], "{0}") + "".join(line(f"M{x} 184C{x - 8} {184 - h * .4} {x + 9} {184 - h * .6} {x + 1} {184 - h}", "{0}", 4) for x, h in ((12, 60), (22, 44), (32, 30), (206, 34), (218, 58), (230, 72)))
    bubbles = "".join(f'<circle cx="{n(r.uniform(10, 230))}" cy="{n(r.uniform(20, 150))}" r="{n(r.uniform(1, 3.4))}" fill="none" stroke="#fff" stroke-width=".7" opacity=".55"/>' for _ in range(16))
    scene("deep-sea", down("sky", (0, "{2}"), (.45, "{1}"), (1, "{0}")) + down("ray", (0, "#fff", .7), (.5, "{3}", .3), (1, "{3}", 0)) + down("bell", (0, "#fff", .95), (.5, "{3}", .9), (1, "{2}", .85)) + halo("glow", "{3}", .55),
          sky(), blur(rays, 3), fish, bed, jelly(184, 116, .58, .8), jelly(124, 76, 1.25), bubbles)

def string_lights():
    r = random.Random(16)
    c = ["{0}", "{3}", "{1}", "{2}"]
    bokeh = "".join(dot(r.uniform(0, W), r.uniform(0, H), r.uniform(5, 14), r.choice(c), op(round(r.uniform(.12, .38), 2))) for _ in range(34))
    out, glow, k = "", "", 0
    for y0, y1, sag, count, s in ((6, -6, 40, 7, .8), (52, 30, 52, 6, 1.15), (112, 92, 44, 5, 1.4)):
        at = lambda t: (t * 260 - 10, y0 + (y1 - y0) * t + sag * 4 * t * (1 - t))
        out += line("M" + pts([at(i / 24) for i in range(25)]), "#0A0B10", 1.4 * s)
        for i in range(count):
            x, y = at((i + .5) / count)
            col = c[k % 4]; k += 1
            glow += dot(x, y + 15 * s, 40 * s, f"url(#g{col[1]})")
            out += g(box(-2.6, -1, 5.2, 6, "#0A0B10") +
                     path("M-2.400 5C-3 9-7 10-7 15.500C-7 20-4 23 0 23C4 23 7 20 7 15.500C7 10 3 9 2.400 5Z", col) + oval(0, 15.5, 3, 4.6, "#fff", op(.85)), f'transform="translate({n(x)} {n(y)}) scale({s})"')
    scene("string-lights", down("sky", (0, "#0B0E22"), (1, "#1B1430")) + "".join(halo(f"g{i}", "{%d}" % i, .75) for i in range(4)), sky(), blur(bokeh, 2), glow, out)

def scan():
    """A light that sweeps a dark road."""
    r = random.Random(1)
    grid = "".join(f"M120 104L{x} 184" for x in range(-480, 721, 50)) + "".join(f"M0 {n(104 + 78 * (i / 8) ** 2)}H240" for i in range(1, 9))
    car = path("M44 112C46 98 58 92 74 90L90 70C94 65 100 63 108 63H132C140 63 146 65 150 70L166 90C182 92 194 98 196 112L193 126C192 130 190 131 186 131H54C50 131 48 130 47 126Z", "#08090D")
    glass = path("M82 89L95 72C97 69 101 68 107 68H133C139 68 143 69 145 72L158 89Z", "{1}", op(.35))
    bar = "M58 105H182"
    scene("scan", down("sky", (0, "#050304"), (.58, "{1}"), (.59, "{0}"), (1, "{0}")) + across("beam", (0, "{2}", .15), (.35, "{2}", .7), (.64, "#fff"), (.8, "{2}"), (1, "{2}", .2)) + halo("glow", "{2}"),
          sky(), city(r, 104, 8, 34, "#0A0304", (9, 18), ["{2}"], .8), oval(138, 104, 128, 54, "url(#glow)"), line(grid, "{2}", .7, op(.6)), oval(120, 134, 88, 9, "#050203"), blur(oval(140, 140, 70, 8, "{2}"), 5, op(.75)),
          car, glass, line("M74 90H166", "{2}", .8, op(.7)), blur(line(bar, "{2}", 8), 5), '<rect x="56" y="102.500" width="128" height="5" rx="2.500" fill="url(#beam)"/>', blur(oval(138, 105, 24, 4, "#fff"), 3), box(62, 131, 20, 9, "#050506"), box(158, 131, 20, 9, "#050506"))

def lava():
    r = random.Random(18)
    smoke = "".join(oval(118 + r.gauss(0, 14) * (1 + (60 - y) / 40), y, r.uniform(14, 30), r.uniform(9, 17), r.choice(["{1}", "{0}"]), op(.85)) for y in range(4, 58, 3) for _ in (0, 1))
    mount = path("M-10 184L30 142L58 118L88 76C96 66 104 70 110 71C120 73 132 66 142 76L176 116L206 138L250 184Z", "url(#rock)")
    flow = "M108 71C120 76 128 72 134 71C138 86 128 92 134 104C140 116 154 120 152 136C150 152 170 160 180 184H146C140 168 126 160 128 146C130 132 118 128 118 114C118 100 108 92 108 71Z"
    flow2 = "M102 72C106 84 98 92 92 104C86 116 92 124 80 138C72 150 58 160 52 184H70C74 166 88 158 96 144C104 130 98 122 106 108C110 96 108 84 110 73Z"
    jets = "".join(line(f"M{118 + a * .3:.0f} 72Q{118 + a * .7:.0f} {72 - h} {118 + a} {72 - h * .55:.0f}", c, w) for a, h, c, w in ((-46, 58, "{2}", 2.4), (-26, 66, "{3}", 3), (-9, 60, "{4}", 3.4), (12, 62, "{4}", 3.4), (30, 64, "{3}", 3), (50, 54, "{2}", 2.4)))
    scene("lava", down("sky", (0, "{0}"), (.75, "{1}"), (1, "{2}")) + down("rock", (0, "#2A0E0C"), (1, "#0B0405")) + halo("glow", "{3}") + down("hot", (0, "#fff"), (.12, "{4}"), (.5, "{3}"), (1, "{2}")),
          sky(), oval(120, 66, 104, 78, "url(#glow)"), blur(smoke, 5), blur(jets, 3), jets, mount, blur(path(flow, "{2}") + path(flow2, "{2}"), 5), path(flow, "url(#hot)"), path(flow2, "url(#hot)"), sparks(r, 40, 120, 40, 74, 4, ["{4}", "{3}"]))

def frost():
    r = random.Random(2)
    arm = "M0 0V-66M0-18L-12-29M0-18L12-29M0-32L-17-47M0-32L17-47M0-47L-10-57M0-47L10-57M-9-26V-34M9-26V-34"
    flake = "".join(g(f'<path d="{arm}"/>', f'transform="rotate({60 * i})"') for i in range(6)) + '<path d="M0-12L10.400-6V6L0 12L-10.400 6V-6Z"/>'
    ice = ""
    for x, w, h, a, c in ((-6, 34, 74, 14, "{1}"), (24, 24, 54, -6, "{2}"), (52, 18, 32, 12, "{1}"), (184, 20, 36, -12, "{1}"), (212, 27, 62, 8, "{2}"), (244, 36, 84, -12, "{1}")):
        ice += g(poly([(-w / 2, 12), (-w * .42, -h * .7), (-w * .05, -h), (0, 12)], c) + poly([(0, 12), (-w * .05, -h), (w * .4, -h * .74), (w / 2, 12)], "{0}", op(.75)) + line(f"M{n(-w * .05)} {n(-h)}L0 12", "{3}", .8, op(.8)), f'transform="translate({x} 178) rotate({a})"')
    scene("frost", around("sky", (0, "{2}"), (.45, "{1}"), (1, "{0}"), at='cy=".46" r=".75"'), sky(), stars(r, 60, big=1.7),
          g(blur(g(flake, 'fill="none" stroke="{0}" stroke-width="8" stroke-linecap="round"'), 5, op(.6)) + g(flake, 'fill="none" stroke="{3}" stroke-width="4.200" stroke-linecap="round" stroke-linejoin="round"'), 'transform="translate(120 80) rotate(12)"'), ice)

def fireworks():
    r = random.Random(23)
    def burst(x, y, d, c, k=26):
        rays, tips = "", ""
        for i in range(k):
            a, l = i / k * math.tau + r.uniform(-.05, .05), d * r.uniform(.8, 1)
            p = lambda t, f: (x + math.cos(a) * l * t, y + math.sin(a) * l * t + f * d * t * t)
            (ax, ay), (bx, by), (cx, cy) = p(.22, .1), p(.65, .1), p(1, .14)
            rays += f"M{n(ax)} {n(ay)}Q{n(bx)} {n(by)} {n(cx)} {n(cy)}"
            tips += dot(cx, cy, 1.4, "#fff")
        return dot(x, y, d * 1.25, "url(#g%s)" % c[1], op(.55)) + blur(line(rays, c, 2.6), 2) + line(rays, c, 1.2) + tips
    base = city(r, 158, 7, 32, INK, (8, 17), ["{2}"], .9)
    scene("fireworks", down("sky", (0, "{0}"), (1, "#241A4A")) + "".join(halo(f"g{i}", "{%d}" % i, .8) for i in range(1, 6)),
          sky(), stars(r, 40, 0, 110), burst(176, 50, 45, "{4}", 28), burst(66, 46, 40, "{1}"), burst(120, 88, 34, "{2}"), burst(28, 100, 21, "{3}", 18), burst(212, 108, 22, "{5}", 18), base, box(0, 158, W, 24, "#0A0B1C"),
          blur("".join(box(x, 160, 13, 20, c) for x, c in ((58, "{1}"), (114, "{2}"), (170, "{4}"), (206, "{5}"), (22, "{3}"))), 3, op(.55)))

def poison():
    r = random.Random(7)
    glass = "M104 34H136V66C136 72 140 76 145 81C160 95 166 108 166 122C166 146 146 162 120 162C94 162 74 146 74 122C74 108 80 95 95 81C100 76 104 72 104 66Z"
    liquid = "M76 112C90 104 104 118 120 112C136 106 150 116 164 110C168 140 150 160 120 160C90 160 72 140 76 112Z"
    bubbles = "".join(dot(x, y, s, "{4}", op(.9)) + dot(x - s * .3, y - s * .3, s * .3, "#fff") for x, y, s in ((100, 132, 6), (122, 126, 4), (138, 140, 7), (112, 148, 3.5), (148, 124, 3), (92, 120, 3), (120, 92, 4.5), (112, 74, 3), (126, 58, 2.6)))
    fumes = line("M120 26C108 14 132 6 118-8M108 24C92 16 100 2 88-6M132 24C148 14 138 4 152-6", "{3}", 7)
    drips = "".join(path(f"M{x} -4h{w}v{h}a{w / 2} {w / 2} 0 0 1-{w} 0Z", "{2}") for x, w, h in ((-4, 14, 40), (12, 10, 22), (24, 13, 58), (40, 9, 16), (192, 10, 20), (204, 14, 50), (221, 9, 26), (232, 12, 66)))
    scene("poison", around("sky", (0, "{1}"), (1, "{0}"), at='r=".72"') + halo("glow", "{3}", .75) + down("juice", (0, "{4}"), (.35, "{3}"), (1, "{2}")),
          sky(), oval(120, 118, 104, 82, "url(#glow)"), blur(drips, 5, op(.7)), drips, box(-4, -4, 56, 9, "{2}"), box(190, -4, 56, 9, "{2}"), blur(fumes, 5, op(.75)), path(glass, "#fff", op(.1)), path(liquid, "url(#juice)"), bubbles,
          path(glass, "none", 'stroke="#fff" stroke-width="2.600" opacity=".85"'), line("M86 118C87 106 92 98 99 91", "#fff", 4, op(.75)), '<rect x="98" y="26" width="44" height="10" rx="4" fill="#C08A54"/>', oval(120, 166, 60, 5, "{3}", 'opacity=".4" filter="url(#b3)"'))

def red_moon():
    r = random.Random(31)
    craters = "".join(oval(x, y, a, b, "{1}", op(.33)) for x, y, a, b in ((104, 56, 14, 10), (142, 48, 9, 7), (128, 82, 16, 9), (96, 88, 7, 6), (154, 74, 7, 9), (118, 38, 6, 4)))
    bat = lambda x, y, s: g(path("M0 0C-2-3-3-4-3-6L-1.500-4.500H1.500L3-6C3-4 2-3 0 0ZM0-2C-6-9-13-9-19-5C-14-5-13-2-12 1C-9-2-6-1-5 2C-3 0-1 1 0 5C1 1 3 0 5 2C6-1 9-2 12 1C13-2 14-5 19-5C13-9 6-9 0-2Z", INK), f'transform="translate({x} {y}) scale({s}) rotate({int(r.uniform(-14, 14))})"')
    scene("red-moon", down("sky", (0, "{0}"), (1, "{1}")) + halo("glow", "{3}", .85) + around("moon", (0, "#FFC9B4"), (.45, "{3}"), (1, "{2}"), at='cx=".38" cy=".34" r=".8"'),
          sky(), stars(r, 40, 0, 110), dot(124, 68, 112, "url(#glow)"), dot(124, 68, 50, "url(#moon)"), craters, blur(oval(60, 84, 60, 5, "{0}") + oval(190, 64, 54, 4, "{0}") + oval(150, 104, 66, 5, "{0}"), 3, op(.75)),
          bat(82, 40, .9), bat(160, 32, .65), bat(178, 58, 1), bat(66, 66, .5), hill(142, [(8, 34, 2), (2, 9, 0)], "{0}"), hill(160, [(6, 40, 0)], INK), bare(r, 34, 170, 36, -1.42, 6.5, INK, 6), "".join(line(f"M{x} 176V{158 - (x % 3)}M{x - 6} 164H{x + 6}", INK, 2) for x in (150, 168, 190, 208, 224)))

def ghosts():
    r = random.Random(13)
    def ghost(x, y, s, o, look=0):
        body = "M-20 34C-24 0-20-34 0-34C20-34 24 0 20 34C15 27 12 38 7 32C3 27-1 38-6 32C-11 27-15 38-20 34Z"
        return g(blur(path(body, "{3}"), 9, op(.65)) + path(body, "url(#veil)") + oval(-7 + look, -12, 3.2, 5, INK) + oval(7 + look, -12, 3.2, 5, INK) + oval(look, 0, 3, 4.4, INK, op(.85)), f'transform="translate({x} {y}) scale({s})" opacity="{o}"')
    trunks = lambda xs, c, o: "".join(g(bare(r, x, 184, h, -1.57 + r.uniform(-.08, .08), w, c, 3), op(o)) for x, h, w in xs)
    scene("ghosts", down("sky", (0, "{0}"), (.6, "{1}"), (1, "{2}")) + down("veil", (0, "#fff"), (.6, "{3}", .95), (1, "{2}", .35)) + halo("moon", "{3}", .9),
          sky(), dot(196, 34, 50, "url(#moon)"), dot(196, 34, 13, "{3}"), trunks(((20, 84, 5), (60, 74, 4), (104, 78, 4), (150, 72, 4), (188, 82, 5), (226, 76, 5)), "{2}", .3), ghost(58, 88, .6, .6, 2), ghost(190, 98, .72, .75, -2),
          blur(oval(120, 150, 150, 14, "{2}"), 9, op(.8)), trunks(((4, 104, 10), (238, 100, 10)), INK, 1), ghost(120, 88, 1.35, 1), blur(oval(60, 170, 90, 9, "{3}") + oval(190, 174, 80, 8, "{3}"), 9, op(.6)))

MAPLE = "M0 14V4C-3 6-7 6-9 5L-8 2L-14-3L-12-4L-13-9L-9-8L-8-10L-4-5L-5-13L-2.500-12L0-17L2.500-12L5-13L4-5L8-10L9-8L13-9L12-4L14-3L8 2L9 5C7 6 3 6 0 4"
def autumn():
    r = random.Random(17)
    leaf = lambda x, y, s, a, c: g(path(MAPLE, c) + line("M0 14V-10M0 2L-9-4M0 2L9-4", INK, .7, op(.35)), f'transform="translate({x} {y}) rotate({a}) scale({s})"')
    def tree(x, base, s):
        q = random.Random(int(x))
        leaves = "".join(oval(x + a * s, base - 58 * s + b * s, q.uniform(2.5, 5) * s, q.uniform(2, 3.6) * s, q.choice(["{1}", "{2}", "{3}", "{1}", "{2}"]), f'transform="rotate({q.randint(-50, 50)} {n(x + a * s)} {n(base - 58 * s + b * s)})"') for a, b in [(math.cos(t) * d * 34, math.sin(t) * d * 24) for t, d in [(q.uniform(0, 6.3), q.random() ** .6) for _ in range(120 if s > 1 else 60)]])
        return bare(q, x, base, 24 * s, -1.57, 4.6 * s, "#2A1208", 4) + leaves
    ground = hill(140, [(4, 40, 1)], "{3}") + hill(154, [(5, 30, 0)], "{0}")
    scene("autumn", down("sky", (0, "{3}"), (.35, "{1}"), (.85, "{2}")) + halo("sun", "#fff", .95),
          sky(), oval(150, 92, 100, 72, "url(#sun)"), blur("".join(tree(x, 142, .62) for x in (18, 96, 146, 226)), 1, op(.75)), ground, tree(56, 158, 1.45), tree(200, 156, 1.1),
          "".join(dot(r.uniform(0, W), r.uniform(156, 180), r.uniform(1.5, 3), r.choice(["{1}", "{2}", "{4}"])) for _ in range(46)),
          leaf(124, 58, 1.1, 24, "{3}"), leaf(146, 112, 1.5, -38, "{1}"), leaf(106, 124, 1.9, 60, "{3}"), leaf(172, 30, .8, 100, "{4}"), leaf(232, 128, 1.2, 12, "{2}"), leaf(14, 146, 1.3, -20, "{4}"))

def snow():
    r = random.Random(19)
    def white(x, base, h):
        w, out = h * .27, box(x - 1.6, base - 5, 3.2, 7, "#241812")
        for i in range(3, -1, -1):
            t = .4 + i * .2
            y = base - h + h * .28 * i
            out += poly([(x, y), (x - w * t, y + h * .3), (x + w * t, y + h * .3)], "#12304A") + path(f"M{n(x)} {n(y)}L{n(x - w * t * .74)} {n(y + h * .22)}Q{n(x - w * t * .4)} {n(y + h * .15)} {n(x - w * t * .2)} {n(y + h * .2)}Q{n(x + w * t * .1)} {n(y + h * .14)} {n(x + w * t * .3)} {n(y + h * .19)}Q{n(x + w * t * .5)} {n(y + h * .16)} {n(x + w * t * .74)} {n(y + h * .22)}Z", "{1}")
        return out
    house = g(box(-19, -20, 38, 24, "#3A2218") + path("M-27-18L0-42L27-18L22-16L0-34L-22-16Z", "{1}") + path("M-22-17L0-36L22-17Z", "#2A1812") + box(9, -42, 6, 12, "#3A2218") + box(8, -44, 8, 3, "{1}") + box(-12, -13, 9, 9, "#FFD27A") + box(4, -13, 8, 17, "#FFD27A", op(.55)) + dot(-7, -8, 24, "url(#lamp)"), 'transform="translate(134 140)"')
    flakes = "".join(dot(r.uniform(0, W), r.uniform(0, H), r.choice([.8, 1.1, 1.6, 2.4]), "{1}", op(round(r.uniform(.5, 1), 2))) for _ in range(95))
    scene("snow", down("sky", (0, "{0}"), (.8, "{2}")) + halo("lamp", "#FFC45A", .8), sky(), stars(r, 40, 0, 80), dot(58, 34, 11, "{1}", op(.9)), blur(dot(58, 34, 18, "{2}"), 9),
          "".join(pine(x, 126 + x % 7, 30 + x * 7 % 23, "{2}", op(.45)) for x in range(4, 244, 11)), hill(124, [(7, 40, 1)], "{2}", op(.8)), white(184, 140, 58), white(92, 136, 44), hill(138, [(5, 34, 3)], "#DCEBFF"), house, white(28, 160, 88), white(222, 162, 82), hill(158, [(5, 38, 0)], "{1}"), flakes)

def sunset():
    r = random.Random(20)
    glints = "".join(box(120 - w / 2 + r.uniform(-7, 7), 120 + i * 4.6, w, 1.9, "#fff", op(round(.85 - i * .05, 2))) for i, w in enumerate((62, 44, 56, 34, 48, 26, 40, 22, 32, 16, 26, 12)))
    def palm(x, y, s, lean):
        top = (lean * 34, -92)
        trunk = path(f"M-4 0C{n(lean * 4 - 2)} -40 {n(top[0] - 5)} -70 {n(top[0] - 1.6)} {top[1]}H{n(top[0] + 1.6)}C{n(top[0] - 0)} -68 {n(lean * 6 + 5)} -38 5 0Z", INK)
        leaves = ""
        for a, l in ((-168, 40), (-140, 38), (-112, 30), (-68, 30), (-40, 38), (-12, 40), (14, 32), (166, 32)):
            c, si = math.cos(math.radians(a)), math.sin(math.radians(a))
            ex, ey = c * l, si * l * .7 + 13
            leaves += path(f"M0 0Q{n(c * l * .5)} {n(si * l - 6)} {n(ex)} {n(ey)}Q{n(c * l * .5)} {n(si * l * .55 + 4)} 0 0Z", INK)
        return g(trunk + g(leaves, f'transform="translate({n(top[0])} {top[1]})"'), f'transform="translate({x} {y}) scale({s})"')
    birds = line("M84 46q5-5 8 0q4-5 8 0M104 34q4-4 6.500 0q3-4 6.500 0M70 32q3-3 5 0q2.500-3 5 0", INK, 1.3)
    streaks = blur(oval(60, 62, 70, 3.5, "{3}") + oval(186, 48, 64, 3.5, "{2}") + oval(120, 82, 96, 3, "{3}") + oval(196, 78, 50, 3, "#fff", op(.6)), 2, op(.75))
    scene("sunset", down("sky", (0, "{0}"), (.3, "{1}"), (.5, "{2}"), (.66, "{3}")) + down("sea", (0, "{3}"), (.35, "{2}"), (1, "{0}")) + halo("glow", "#fff", .9),
          sky(), dot(120, 104, 88, "url(#glow)"), streaks, dot(120, 104, 29, "#FFF3C4"), box(0, 117, W, 64, "url(#sea)"), glints, birds, path("M-6 184C24 160 70 168 96 184Z", INK), palm(28, 176, 1.24, .55), palm(10, 180, .95, -.35), palm(222, 186, .9, -.7), path("M196 184C214 172 234 174 246 176V184Z", INK))

def surf():
    r = random.Random(27)
    # The face of the wave, its hollow, then its crest falling forward.
    body = "M-6 184V128C34 128 58 104 78 76C98 48 132 30 166 38C192 44 206 62 204 80C190 66 168 64 154 76C136 92 138 122 164 136C190 148 220 144 246 138V184Z"
    hollow = "M154 76C136 92 138 122 164 136C184 145 204 144 220 142C196 130 182 104 204 80C190 66 168 64 154 76Z"
    lines = "".join(line(f"M-6 {178 - i * 11}C{48 + i * 3} {178 - i * 12} {80 + i * 3} {152 - i * 11} {104 + i * 7} {112 - i * 10}C{118 + i * 5} {88 - i * 6} {136 + i * 3} {70 - i * 3} {158 + i * 2} {60 - i * 2}", "{2}", 2.4, op(.55)) for i in range(5))
    inner = "".join(line(f"M{150 - i * 3 + i * 9} {84 + i * 2}C{144 + i * 8} {100 + i} {150 + i * 8} {122 + i} {172 + i * 9} {134 + i}", "{2}", 1.6, op(.6)) for i in range(4))
    edge = [(78, 76), (92, 58), (110, 45), (132, 38), (154, 37), (174, 41), (190, 50), (200, 62), (205, 76), (207, 90)]
    crest = "M78 76C98 48 132 30 166 38C192 44 208 62 206 86C202 96 198 88 195 78C193 90 187 86 185 72C182 84 176 78 173 64C169 74 163 70 160 58C152 66 148 60 146 52C126 54 102 62 78 76Z"
    foam = "".join(dot(x + r.gauss(0, 3), y + r.gauss(0, 3), r.uniform(1, 3.4), "{3}") for x, y in edge[3:] * 6)
    splash = "".join(dot(206 + r.gauss(0, 20), 140 - abs(r.gauss(0, 13)), r.uniform(1.5, 6), "{3}", op(round(r.uniform(.7, 1), 2))) for _ in range(64))
    spray = "".join(dot(r.uniform(96, 232), r.uniform(12, 60), r.uniform(.5, 1.4), "{3}", op(.85)) for _ in range(50))
    front = "M" + pts([(x, 158 + 5 * math.sin(x / 22) + 2 * math.sin(x / 8 + 1)) for x in range(-6, 247, 6)])
    scene("surf", down("sky", (0, "{4}"), (.5, "{2}"), (.75, "{3}")) + down("body", (0, "{2}"), (.4, "{1}"), (1, "{0}")) + down("in", (0, "{0}"), (1, "{1}")) + halo("sun", "{3}"),
          sky(), dot(46, 40, 62, "url(#sun)"), dot(46, 40, 14, "{3}"), box(0, 112, W, 70, "{4}"), path(body, "url(#body)"), path(hollow, "url(#in)"), inner, lines, path(crest, "{3}"), foam, splash, spray,
          path(front + "L246 184H-6Z", "{4}"), line(front, "{3}", 3, op(.9)), line("M20 172C50 168 70 176 100 171M130 174C160 169 180 177 214 171", "{2}", 1.6, op(.7)))

def blue_flame():
    r = random.Random(28)
    f = lambda k, c, dy=0: path(flame(120, 152 - dy, 104 * k, 140 * k, .1), c)
    wisps = "".join(path(flame(x, y, w, h, l), "{2}", op(.75)) for x, y, w, h, l in ((70, 96, 12, 24, -.3), (172, 82, 13, 28, .3), (92, 46, 8, 18, .1), (156, 38, 9, 20, .3)))
    scene("blue-flame", around("sky", (0, "{1}"), (1, "{0}"), at='cy=".6" r=".72"') + halo("glow", "{2}", .9) + down("a", (0, "{3}"), (.5, "{2}"), (1, "{1}")) + down("c", (0, "{3}"), (.6, "{4}"), (1, "#fff")),
          sky(), oval(120, 110, 112, 88, "url(#glow)"), oval(120, 160, 74, 7, "{2}", 'opacity=".7" filter="url(#b3)"'), blur(f(1.06, "{2}"), 9), f(1, "url(#a)"), f(.72, "{3}", 3), f(.46, "url(#c)", 6), wisps, sparks(r, 34, 120, 46, 130, 6, ["{3}", "{4}"]))

def candy():
    r = random.Random(29)
    puff = lambda x, y, s, c: g(dot(-24, 6, 17, c) + dot(-6, -6, 21, c) + dot(18, 0, 18, c) + dot(36, 10, 13, c) + box(-40, 8, 88, 60, c, 'rx="12"'), f'transform="translate({x} {y}) scale({s})"')
    def lolly(x, y, s, a, c1, c2):
        swirl = ""
        for i in range(6):
            t = math.radians(60 * i)
            p = lambda ang, d: f"{n(math.cos(ang) * d)} {n(math.sin(ang) * d)}"
            swirl += path(f"M0 0Q{p(t + .9, 17)} {p(t + .5, 30)}A30 30 0 0 1 {p(t + 1.02, 30)}Q{p(t + 1.42, 17)} 0 0Z", c2)
        return g('<rect x="-3" y="26" width="6" height="90" rx="3" fill="#fff"/>' + box(-3, 30, 6, 5, "#000", op(.12)) + dot(0, 0, 30, c1) + swirl + '<circle r="29" fill="none" stroke="#fff" stroke-width="2.400" opacity=".8"/>' + line("M-20-10C-17-17-11-21-5-22", "#fff", 4, op(.85)), f'transform="translate({x} {y}) rotate({a}) scale({s})"')
    sweet = lambda x, y, s, a, c: g(path("M-9 0L-22-9C-19-3-19 3-22 9ZM9 0L22-9C19-3 19 3 22 9Z", c) + dot(0, 0, 11, c) + line("M-6-8C-2-3-2 3-6 8M2-10C6-4 6 4 2 10", "#fff", 2.4, op(.85)), f'transform="translate({x} {y}) rotate({a}) scale({s})"')
    bits = "".join(g(f'<rect x="-4" y="-1.300" width="8" height="2.600" rx="1.300" fill="{r.choice(["#fff", "{0}", "{4}", "{3}"])}"/>', f'transform="translate({n(r.uniform(4, 236))} {n(r.uniform(4, 110))}) rotate({int(r.uniform(0, 180))})"') for _ in range(38))
    scene("candy", down("sky", (0, "{2}"), (.7, "{1}")), sky(), bits, puff(30, 108, 1.1, "{1}"), puff(200, 100, 1.1, "{1}"), lolly(164, 66, 1.05, 13, "{4}", "{3}"), lolly(86, 58, 1.4, -9, "#fff", "{0}"),
          puff(196, 146, 1.2, "#fff"), puff(34, 150, 1.2, "#fff"), puff(112, 166, 1.1, "{2}"), sweet(186, 150, 1.2, -18, "{0}"), sweet(48, 154, 1.2, 20, "{3}"))

def gold():
    r = random.Random(30)
    out = ""
    for i in range(9):
        y, f = 8 + i * 21, i * .72
        top = [(x, y + 15 * math.sin(x / 38 + f) + 6 * math.sin(x / 17 + f * 1.7)) for x in range(-8, 249, 8)]
        out += poly(top + [(248, H + 8), (-8, H + 8)], f"url(#f{i % 3})") + line("M" + pts(top), "{3}", 1.3, op(.85)) + blur(line("M" + pts([(x, yy + 5) for x, yy in top]), "{2}", 5), 3, op(.6))
    glitter = "".join(dot(r.uniform(0, W), r.uniform(0, H), r.uniform(.5, 1.5), "{3}", op(round(r.uniform(.5, 1), 2))) for _ in range(70))
    star = lambda x, y, s: dot(x, y, s * 1.3, "url(#glow)") + path(f"M{x} {y - s}Q{x} {y} {x + s} {y}Q{x} {y} {x} {y + s}Q{x} {y} {x - s} {y}Q{x} {y} {x} {y - s}Z", "#fff")
    fold = lambda i, a, b, c: f'<linearGradient id="f{i}" x1="0" y1="0" x2=".15" y2="1"><stop offset="0" stop-color="{a}"/><stop offset=".16" stop-color="{b}"/><stop offset=".5" stop-color="{c}"/></linearGradient>'
    scene("gold", down("sky", (0, "{0}"), (1, "{1}")) + fold(0, "{2}", "{1}", "{0}") + fold(1, "{4}", "{1}", "{0}") + fold(2, "{3}", "{2}", "{1}") + halo("glow", "#fff", .9), sky(), out, glitter, star(66, 52, 15), star(176, 86, 20), star(116, 128, 11), star(206, 28, 9))

def heart():
    r = random.Random(33)
    h = "M120 146C76 116 60 92 60 68C60 46 76 34 92 34C105 34 115 42 120 53C125 42 135 34 148 34C164 34 180 46 180 68C180 92 164 116 120 146Z"
    beat = "M-6 92H66L76 92L84 76L95 116L108 52L122 122L132 84L138 92H246"
    rings = "".join(g(path(h, "none", f'stroke="{{0}}" stroke-width="{n(2.4 / k)}" opacity="{o}"'), f'transform="translate({n(120 - 120 * k)} {n(88 - 88 * k)}) scale({k})"') for k, o in ((1.22, .6), (1.46, .35), (1.72, .2)))
    scene("heart", around("sky", (0, "{2}"), (1, "{1}"), at='r=".72"') + around("h", (0, "#FF9CBC"), (.4, "{0}"), (1, "{2}"), at='cx=".34" cy=".26" r=".9"'), sky(), box(0, 0, W, H, "#1A0008", op(.35)), rings, blur(path(h, "{0}"), 14), path(h, "url(#h)"), path("M74 64C75 52 83 46 91 45", "none", 'stroke="#fff" stroke-width="6" stroke-linecap="round" opacity=".8"'), blur(line(beat, "#fff", 5), 3, op(.8)), line(beat, "#fff", 2.6))

def jungle():
    r = random.Random(34)
    def fern(x, y, s, a, c, rib):
        out = ""
        for i in range(11):
            t = i / 11
            l = 27 * math.sin(math.pi * min(1, .22 + t * .8))
            for side in (-1, 1): out += path(f"M0 {n(-t * 96)}Q{n(side * l * .5)} {n(-t * 96 - 13)} {n(side * l)} {n(-t * 96 - 4)}Q{n(side * l * .5)} {n(-t * 96 + 3)} 0 {n(-t * 96)}Z", c)
        return g(out + path("M0-86Q-3-98 0-108Q3-98 0-86Z", c) + line("M0 0V-98", rib, 1.5), f'transform="translate({x} {y}) rotate({a}) scale({s})"')
    def broad(x, y, s, a, c, rib):
        half = [(0, 0), (14, 2), (25, -8), (28, -20), (9, -17), (30, -26), (31, -39), (9, -33), (29, -45), (26, -56), (8, -49), (22, -62), (15, -74), (0, -92)]
        d = "M0 0" + "".join(f"L{x} {y}" for x, y in half[1:]) + "".join(f"L{-x} {y}" for x, y in half[-2:0:-1]) + "Z"
        return g(path(d, c, f'stroke="{c}" stroke-width="3" stroke-linejoin="round"') + line("M0 12V-84M0-2L-20-12M0-2L20-12M0-18L-23-31M0-18L23-31M0-35L-21-49M0-35L21-49M0-52L-15-66M0-52L15-66", rib, 1.4, op(.8)), f'transform="translate({x} {y}) rotate({a}) scale({s})"')
    rays = "".join(poly([(150, -20), (x, 190), (x + w, 190)], "{3}", op(.3)) for x, w in ((-40, 34), (40, 30), (110, 34), (190, 36)))
    vines = line("M52-4C58 40 40 60 50 92M188-4C180 34 196 48 186 80", "{0}", 2.4)
    scene("jungle", down("sky", (0, "{3}"), (.5, "{2}"), (1, "{1}")) + halo("sun", "#fff", .95), sky(), dot(146, 40, 88, "url(#sun)"), blur(rays, 5), blur("".join(broad(x, y, .8, a, "{1}", "{1}") for x, y, a in ((60, 130, -20), (100, 150, 10), (150, 150, -8), (196, 134, 22))), 2, op(.65)), vines,
          fern(70, 190, 1, -14, "{2}", "{1}"), fern(174, 192, 1.05, 16, "{2}", "{1}"), broad(-4, 120, 1.15, 62, "{1}", "{2}"), broad(244, 112, 1.2, -64, "{1}", "{2}"), broad(18, 196, 1.2, 24, "{1}", "{3}"), broad(224, 198, 1.2, -26, "{1}", "{3}"), fern(-2, 6, .9, 128, "{0}", "{1}"), fern(244, 2, .9, -130, "{0}", "{1}"), fern(122, 206, .62, 2, "{1}", "{2}"))

def hazard():
    r = random.Random(35)
    bands = "".join(poly([(x, -10), (x + 32, -10), (x - 158, 190), (x - 190, 190)], "{0}") for x in range(-20, 480, 64))
    wear = "".join(line(f"M{n(x)} {n(y)}l{n(r.uniform(3, 15))} {n(r.uniform(-4, 4))}", "{2}", r.uniform(.4, 1.4), op(.4)) for x, y in ((r.uniform(0, W), r.uniform(0, H)) for _ in range(70)))
    sign = lambda s: f"M120 {n(86 - 58 * s)}L{n(120 + 64 * s)} {n(86 + 50 * s)}H{n(120 - 64 * s)}Z"
    scene("hazard", halo("glow", "{0}", .5) + down("shade", (0, "#fff", .22), (.4, "#fff", 0), (1, "#000", .5)), box(0, 0, W, H, "{2}"), bands, wear, box(0, 0, W, H, "url(#shade)"),
          blur(path(sign(1.12), "#000", 'stroke="#000" stroke-width="14" stroke-linejoin="round"'), 9, op(.75)), path(sign(1), "{2}", 'stroke="{2}" stroke-width="19" stroke-linejoin="round"'), path(sign(.93), "{1}", 'stroke="{1}" stroke-width="10" stroke-linejoin="round"'), path("M112 62H128L125 100H115Z", "{3}", 'stroke="{3}" stroke-width="4" stroke-linejoin="round"'), dot(120, 116, 7.4, "{3}"))

def ready():
    r = random.Random(36)
    pad = "M76 52C88 48 98 56 106 56H134C142 56 152 48 164 52C182 58 198 98 198 124C198 142 184 148 172 138C162 130 156 116 144 116H96C84 116 78 130 68 138C56 148 42 142 42 124C42 98 58 58 76 52Z"
    stick = lambda x, y: dot(x, y, 14, "#0B1120") + f'<circle cx="{x}" cy="{y}" r="13" fill="none" stroke="{{2}}" stroke-width="2.200"/>' + dot(x, y, 7.5, "#26365A")
    lit = lambda x, y, c: dot(x, y, 11, c, 'opacity=".7" filter="url(#b3)"') + dot(x, y, 5.4, c) + dot(x - 1.4, y - 1.6, 1.6, "#fff", op(.8))
    cross = path("M75 68H85V76H93V86H85V94H75V86H67V76H75Z", "{1}")
    bits = "".join(dot(r.uniform(0, W), r.uniform(0, H), r.uniform(.6, 2), r.choice(["{1}", "{2}", "{3}", "#fff"]), op(round(r.uniform(.3, .8), 2))) for _ in range(46))
    scene("ready", around("sky", (0, "{0}"), (1, "#070B16"), at='r=".8"') + down("body", (0, "#3C5078"), (.5, "{0}"), (1, "#101A30")) + halo("a", "{2}", .6) + halo("b", "{1}", .6),
          sky(), dot(58, 100, 88, "url(#b)"), dot(184, 92, 92, "url(#a)"), bits, blur(path(pad, "{2}"), 9, op(.7)), path(pad, "url(#body)", 'stroke="{2}" stroke-width="2.200"'), blur(cross, 3), cross, lit(160, 68, "{3}"), lit(172, 80, "{1}"), lit(148, 80, "{2}"), lit(160, 92, "{3}"), stick(100, 100), stick(140, 100), '<rect x="110" y="70" width="20" height="8" rx="4" fill="{3}"/>')

def arcade():
    r = random.Random(37)
    side = "M78 184V96L68 78L84 14H156L172 78L162 96V184Z"
    ship = path("M0-9L3-1L10 5V9L3 6H-3L-10 9V5L-3-1Z", "#fff")
    screen = '<rect x="89" y="38" width="62" height="42" rx="3" fill="#0A0626"/>' + stars(random.Random(3), 0) + "".join(dot(r.uniform(92, 148), r.uniform(41, 77), .7, "#fff", op(.7)) for _ in range(18)) + g(ship, 'transform="translate(120 70) scale(.8)"') + line("M120 60V54M120 50V46", "{4}", 1.8) + "".join(path("M-5 0L0-5L5 0L0 4Z", c, f'transform="translate({x} {y})"') for x, y, c in ((101, 47, "{2}"), (112, 45, "{3}"), (130, 46, "{2}"), (141, 48, "{3}")))
    glow = "".join(poly([(x, -4), (x + 16, -4), (x + 62 * s, 184), (x + 16 * s, 184)], c, op(.25)) for x, s, c in ((20, -1, "{1}"), (44, 1.2, "{2}"), (186, -1.2, "{4}"), (206, 1, "{3}")))
    small = lambda x, c: g(path(side, "#120A34", f'stroke="{c}" stroke-width="3"') + box(91, 40, 58, 38, c, op(.75)) + box(86, 19, 68, 11, c), f'transform="translate({x} 62) scale(.68)" opacity=".75"')
    scene("arcade", down("sky", (0, "#0B0628"), (1, "{0}")) + down("body", (0, "{0}"), (1, "#150A48")) + halo("glow", "{1}", .8), sky(), blur(glow, 5), small(-44, "{4}"), small(121, "{2}"), oval(120, 178, 90, 9, "{1}", 'opacity=".6" filter="url(#b5)"'), dot(120, 62, 84, "url(#glow)"),
          blur(path(side, "none", 'stroke="{2}" stroke-width="7" stroke-linejoin="round"'), 3), path(side, "url(#body)", 'stroke="{2}" stroke-width="2.800" stroke-linejoin="round"'), '<rect x="88" y="19" width="64" height="13" rx="2" fill="{3}"/>', blur(box(88, 19, 64, 13, "{3}"), 5, op(.7)), "".join(box(94 + i * 9, 23, 6, 5, "#fff" if i % 2 else "{2}") for i in range(6)), screen,
          path("M70 88H170L163 104H77Z", "#1E1258", 'stroke="{1}" stroke-width="1.600"'), line("M96 95V84", "#E8E8F0", 3), dot(96, 82, 5.4, "{2}"), dot(94.5, 80.5, 1.6, "#fff"), dot(124, 95, 4, "{4}"), dot(136, 93, 4, "{3}"), dot(148, 95, 4, "{2}"), box(106, 128, 11, 20, "#0A0626"), box(123, 128, 11, 20, "#0A0626"), box(110.500, 132, 2, 8, "{3}"), box(127.500, 132, 2, 8, "{3}"))

for f in (red_night, rift, code, embers, neon, aurora, thunder, galaxy, blossom, deep_sea, string_lights, scan, lava, frost, fireworks, poison, red_moon, ghosts, autumn, snow, sunset, surf, blue_flame, candy, gold, heart, jungle, hazard, ready, arcade): f()
os.makedirs(OUT, exist_ok=True)
for name, svg in S.items(): open(f"{OUT}/{name}.svg", "w").write(svg)
print(len(S), sum(map(len, S.values())) // 1024, "KB")
