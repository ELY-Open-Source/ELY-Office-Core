"""FORECAST.ETS and its kin with a season that is given. How Excel detects one is not known."""
import random

Y, X = "{12;15;11;18;20;16;23;25}", "{1;2;3;4;5;6;7;8}"
TIMES = [X, "{8;7;6;5;4;3;2;1}", "{3;1;2;4;8;5;6;7}", "{1;2;3;4;5;6;7;7}", "{1;1;2;3;4;5;6;7}", "{1;2;3;4;5;6;7;9}", "{1;2;3;5;6;7;8;9}",
         "{1;2;3;4;5;6;9;10}", "{1;2;3;4;5;6;7;12}", "{1;3;5;7;9;11;13;15}", "{1;3;4;5;7;9;10;11}", "{1;2;4;7;8;11;13;14}",
         "{0.5;1;1.5;2;2.5;3;3.5;4}", "{-3;-2;-1;0;1;2;3;4}", "{1;1;1;1;1;1;1;1}", "{1;1;1;2;2;2;3;3}", "{5;5;6;6;7;7;8;8}"]
DATES = ["{44197;44228;44256;44287;44317;44348;44378;44409}", "{44197;44228;44256;44287;44317;44348;44409;44440}",
         "{44197;44562;44927;45292;45658;46023;46388;46753}", "{44227;44255;44286;44316;44347;44377;44408;44439}",
         "{44197;44287;44378;44470;44562;44652;44743;44835}"]


def array(values):
    return "{" + ";".join(map(str, values)) + "}"


def series(rnd, count, period, kind):
    """Seasonal values with a steady trend, noise, a break in the trend or a season that changes."""
    season = [rnd.randrange(-20, 21) for _ in range(max(period, 1))]
    level, step, values = 60, rnd.randrange(-4, 5), []
    for i in range(count):
        if kind == 3 and i == count // 2:
            step = -step
        if kind == 4:
            season[i % len(season)] += rnd.randrange(-6, 7)
        level += step + (rnd.randrange(-6, 7) if kind == 2 else 0)
        values.append(level + (season[i % len(season)] if period > 1 else 0) + rnd.randrange(-(1, 9, 4, 1, 3)[kind], (1, 9, 4, 1, 3)[kind] + 1))
    return values


def smoothing(c):
    """Forecasts, intervals and measures of series with every length up to 24 and some longer ones."""
    rnd = random.Random(27)
    for period in (0, 2, 3, 4, 7, 12):
        for count in [*range(max(2, 2 * period), 25), 30, 36, 48, 60]:
            for kind in range(5 if count < 13 else 2):
                y, x = array(series(rnd, count, period, kind if count < 13 else rnd.randrange(5))), array(range(1, count + 1))
                for statistic in (1, 2, 4, 5, 7):
                    c.call("FORECAST.ETS.STAT", [y, x, str(statistic), str(period)], (1, 1))
                for steps in (1, 3):
                    c.call("FORECAST.ETS", [str(count + steps), y, x, str(period)], (1, 1))
                c.call("FORECAST.ETS.CONFINT", [str(count + 2), y, x, "0.9", str(period)], (1, 1))


def timelines(c):
    """Order, gaps, duplicates, calendar steps, and the limits of every argument."""
    for x in TIMES + DATES:
        for target in (("9", "10.5", "16.5") if x in TIMES else ("44470", "44531", "47119")):
            for tail in ("0", "0,0", "0,1", *(f"0,1,{way}" for way in range(2, 8)), "3"):
                c.call("FORECAST.ETS", [target, Y, x, tail], (1, 1))
            c.call("FORECAST.ETS.CONFINT", [target, Y, x, "0.9,0"], (1, 1))
        for statistic in (6, 8):
            c.call("FORECAST.ETS.STAT", [Y, x, str(statistic), "0"], (1, 1))
    for target in ("9", "8.5", "8", "1", "0", "-5", '"9"', '"x"', "TRUE", "", "#N/A", "{9,10;11,12}", "D!A1", "D!E1:E3", "D!B5"):
        c.call("FORECAST.ETS", [target, Y, X, "0"], (8, 8))
        c.call("FORECAST.ETS", [target, Y, X, "3"], (8, 8))
        c.call("FORECAST.ETS.CONFINT", [target, Y, X, "", "0"], (8, 8))
    lists = (Y, "{12,15,11,18,20,16,23,25}", "{12;15;11}", '{12;"a";11;18;20;16;23;25}', "{12;#N/A;11;18;20;16;23;25}", "D!E1:E8", "D!A1:A8", "D!C1:C8", "D!K1:K8",
             "5", '"x"', "", "#DIV/0!", "D!I1:I8", "D!H1:H8", "(D!E1:E4,D!F1:F4)")
    for y in lists:
        for x in (X, "D!E1:E8", "D!C1:C8", "D!I1:I8", "3", "", "#N/A", '{1;2;3;"4";5;6;7;8}', "{1,2;3,4;5,6;7,8}", "{1;2;3}"):
            c.call("FORECAST.ETS", ["9", y, x, "0"], (8, 8))
    for value in ("0", "2", "-1", "0.5", "1.9", '"2"', '"x"', "#N/A", "{0,2}", "7", "8", "9", "3", "0.99", "D!B5"):
        c.call("FORECAST.ETS", ["9", Y, X, value], (8, 8))
        c.call("FORECAST.ETS", ["9", Y, X, "0", value], (8, 8))
        c.call("FORECAST.ETS", ["9", Y, X, "0", "1", value], (8, 8))
        c.call("FORECAST.ETS.STAT", [Y, X, value, "0"], (8, 8))
        c.call("FORECAST.ETS.CONFINT", ["9", Y, X, value, "0"], (8, 8))


GROUPS = (smoothing, timelines)
