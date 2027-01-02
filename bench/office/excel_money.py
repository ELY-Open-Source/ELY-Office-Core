"""Cases for the financial functions. excel_cases.py adds them to its own."""
import calendar
import datetime
import itertools

from excel_cases import array
from excel_numeric import FEW

EPOCH = datetime.date(1899, 12, 30)
# A number that only 15 digits make whole, for each argument that Excel cuts.
ALMOST = "(3-1*2^-51)"
RATES = (["0.05", "0.1/12", "0.2", "0.0041666667", "1", "0", "-0.05"], ["-1", "-0.5", "-2", "10", "1E-9", *FEW])
PERIODS = (["12", "360", "1", "24.5", "120", "5"], ["0", "-12", "0.5", "1E+10", *FEW])
AMOUNTS = (["1000", "-250000", "123.45", "-1000"], ["0", "1E+10", "1E+300", *FEW])
FUTURE = (["0", "500", "-1000"], FEW)
TYPES = (["0", "1"], ["2", "-1", "0.5", *FEW])
BASES = (["0", "1", "2", "3", "4"], ["5", "-1", "2.9", "", *FEW])
FREQUENCIES = (["2", "1", "4"], ["3", "0", "-1", "2.9", "12", "4.5", ALMOST, *FEW])
WRONG_DAYS = ["0", "-1", "1", "60", "61", "44197.9", "2958465", "2958466", '"1/2/2021"', *FEW]


def serial(year, month, day):
    return (datetime.date(year, month, min(day, calendar.monthrange(year, month)[1])) - EPOCH).days


def day(c, low=1995, high=2035):
    """Month ends and leap days decide most differences between the day counts."""
    pick = c.random.choice([1, 15, 28, 29, 30, 31, 31, c.random.randint(1, 28)])
    return serial(c.random.randint(low, high), c.random.randint(1, 12), pick)


def sample(c, name, make, count, span=(1, 1)):
    for _ in range(count):
        c.call(name, [None if arg is None else str(arg) for arg in make()], span)


def each(c, name, *pools):
    """Every combination of plain values."""
    for args in itertools.product(*pools):
        c.call(name, [str(arg) for arg in args], (1, 1))


def annuities(c):
    rates = (RATES[0] + c.reals(30, 0, 0.3), RATES[1])
    amounts = (AMOUNTS[0] + c.reals(20, -5000, 5000), AMOUNTS[1])
    for name in ("PV", "FV"):
        c.product(name, [rates, PERIODS, amounts, FUTURE, TYPES], 900, [3, 4, 5])
    c.product("NPER", [rates, (["-100", "-2000", "50"] + c.reals(15, -900, -1), AMOUNTS[1]), amounts, FUTURE, TYPES], 900, [3, 4, 5])
    guess = (["0.1", "0.01", "0.5"], ["0", "-0.5", "-1", "-2", "10", *FEW])
    c.product("RATE", [PERIODS, (["-100", "-300", "50"], AMOUNTS[1]), (["1000", "-250000", "5000"], AMOUNTS[1]), FUTURE, TYPES, guess], 900,
              [3, 4, 5, 6])
    def loan():
        periods = c.random.choice([3, 10, 12, 24, 60, 120, 240, 360])
        present = c.random.choice([1000, 25000, 250000, 8765.43])
        factor = c.random.uniform(1.0, 2.5) if c.random.random() < 0.85 else c.random.uniform(0.3, 1.0)
        args = [periods, round(-present / periods * factor, 2), present, c.random.choice([0, 0, 500, -1000]), c.random.choice([0, 1])]
        return args[:c.random.choice([3, 4, 5])]
    sample(c, "RATE", loan, 500)
    period = (["1", "2", "5", "12"], ["0", "-1", "13", "1.5", "361", ALMOST, *FEW])
    for name in ("IPMT", "PPMT"):
        c.product(name, [rates, period, PERIODS, amounts, FUTURE, TYPES], 800, [4, 5, 6])
    c.product("ISPMT", [rates, (["1", "0", "5", "12"], ["-1", "1.5", "400", *FEW]), PERIODS, amounts], 600)
    for name in ("CUMIPMT", "CUMPRINC"):
        c.product(name, [(["0.05", "0.1/12", "0.2"] + c.reals(15, 0.001, 0.3), ["0", "-0.05", *FEW]),
                         (["12", "360", "24", "24.9"], ["0", "-1", "0.5", ALMOST, *FEW]), (["1000", "250000"], ["0", "-1000", *FEW]),
                         (["1", "2", "5", "1.9"], ["0", "0.5", "-1", "13", ALMOST, *FEW]),
                         (["12", "5", "6", "7.9"], ["0", "1", "13", "400", ALMOST, *FEW]), TYPES], 800)
    compounding = (["4", "12", "1", "365", "2.9"], ["0", "0.9", "-1", "1E+10", ALMOST, *FEW])
    for name in ("EFFECT", "NOMINAL"):
        c.product(name, [(["0.05", "0.1", "0.2", "1"] + c.reals(60, 0.001, 3), ["0", "-0.05", "1E-12", *FEW]), compounding], 500)
    for span in ("D!E1:E8", "D!E1:F2", "D!E1:F1", "D!E3:E8", "D!A1:A3", "D!E1"):
        for array in ("{2,3;4,5}", "{2,3,4,5,6}", "{2;3;4;5;6}", "{2}"):
            c.call("DOLLARFR", [span, array])
            c.call("DOLLARDE", [array, span])
            c.call("EFFECT", [span, array])
    positive = (["1000", "2000", "123.45", "2200"] + c.reals(20, 1, 9000), ["0", "-1000", "1E+300", *FEW])
    c.product("PDURATION", [(["0.05", "0.025/12", "0.2"] + c.reals(20, 0.001, 0.4), ["0", "-0.05", "-1", *FEW]), positive, positive], 500)
    c.product("RRI", [(["96", "12", "1", "0.5"], ["0", "-1", *FEW]), positive, positive], 500)
    c.product("DOLLARDE", [(["1.02", "1.1", "-1.125", "0", "100.24"] + c.reals(60, -50, 200), FEW),
                           (["16", "32", "8", "10", "100", "1", "7", "64.9"], ["0", "0.5", "-1", "1E+5", ALMOST, *FEW])], 600)
    c.product("DOLLARFR", [(["1.125", "1.1", "-1.125", "0", "100.75"] + c.reals(60, -50, 200), FEW),
                           (["16", "32", "8", "10", "100", "1", "7", "64.9"], ["0", "0.5", "-1", "1E+5", ALMOST, *FEW])], 600)


def flows(c):
    """Functions that read a list of numbers."""
    lists = ["D!K1:K8", "D!K1:K5", "D!A1:A8", "D!B1:B8", "D!C1:C8", "D!D1:D8", "D!I1:I8", "D!H1:H8", "D!L1:L8", "D!P1:R5", "D!K1", "D!B2",
             "D!B4", "D!B5", "{-100,50,60}", "{-100;110}", "{100,200}", "{-100,-50}", "{0,0}", '{-100,"50",60}', "{-100}",
             "{-1000,3000,-2500}", "(D!K1:K3,D!K4:K5)", "{-100,TRUE,300}", "{-100,#N/A,5}", "5", '"5"', '"abc"', "TRUE", "", "#N/A"]
    made = [array([[c.real(-5000, -100)] + c.reals(c.random.randint(2, 9), 1, 2500)]) for _ in range(150)]
    made += [array([c.reals(c.random.randint(2, 7))]) for _ in range(80)]
    rate = (["0.1", "0.12", "0.05", "0", "-0.05"], ["-1", "-2", "-0.9", "10", *FEW])
    c.product("MIRR", [(made + lists, []), rate, rate], 1000, None, (1, 1))
    sample(c, "MIRR", lambda: [c.random.choice(lists), c.random.choice(rate[0]), c.random.choice(rate[0])], 200)
    growth = [array([c.reals(c.random.randint(1, 8), -0.2, 0.4)]) for _ in range(150)]
    c.product("FVSCHEDULE", [(["1000", "1", "-250.5", "0"], ["1E+300", *FEW]),
                             (growth + [text for text in lists if text] + ["{0.09,0.11,0.1}", "{0.1;0.2}", "0.1", "{-1,0.5}", "{-2,0.5}"], [""])],
              700, None, (1, 1))


def depreciation(c):
    cost = (["10000", "1000000", "2400", "30000"] + c.reals(25, 100, 90000), ["0", "-1000", "1E+300", *FEW])
    salvage = (["1000", "100000", "300", "7500", "0"], ["-100", "20000", "10000", *FEW])
    life = (["5", "6", "10", "3", "7.5"], ["0", "-1", "0.5", "1E+5", ALMOST, *FEW])
    period = (["1", "2", "3", "5", "6", "1.5"], ["0", "-1", "7", "0.5", "11", ALMOST, *FEW])
    c.product("SLN", [cost, salvage, life], 500)
    c.product("SYD", [cost, salvage, life, period], 700)
    c.product("DB", [cost, salvage, life, period, (["12", "7", "1", "6.5"], ["0", "13", "-1", "0.5", "12.9", *FEW])], 900, [4, 5])
    factor = (["2", "1.5", "1", "3"], ["0", "-1", "0.5", "10", *FEW])
    c.product("DDB", [cost, salvage, life, period, factor], 900, [4, 5])
    start = (["0", "1", "0.5", "2", "1.25"], ["-1", "6", "3", *FEW])
    end = (["1", "2", "3", "5", "0.875", "2.5"], ["0", "-1", "11", "6", *FEW])
    c.product("VDB", [cost, salvage, life, start, end, factor, (["FALSE", "TRUE"], ["0", "1", '"TRUE"', '"x"', "D!B5", "#N/A", ""])], 1500,
              [5, 6, 7])
    def asset():
        bought = day(c, 2000, 2025)
        return [c.random.choice([2400, 10000, 35000.5, 150]), bought, bought + c.random.randint(0, 400), c.random.choice([0, 300, 100, 2000]),
                c.random.randint(0, 9), c.random.choice([0.15, 0.1, 0.2, 0.25, 0.3, 0.4, 0.125, 0.05]), c.random.choice([0, 1, 3, 4, None])]
    worth = (["2400", "10000"], ["0", "-1", "100", *FEW])
    left = (["300", "0"], ["-1", "2400", "9999999", *FEW])
    share = (["0.15", "0.25", "0.4", "0.05"], ["0", "-0.1", "1", "0.5", "0.6", "2", *FEW])
    for name in ("AMORDEGRC", "AMORLINC"):
        sample(c, name, asset, 450)
        c.product(name, [worth, (["39679", "44197"], WRONG_DAYS), (["39813", "44561"], WRONG_DAYS), left,
                         (["1", "0", "2", "5"], ["-1", "1.9", "40", ALMOST, *FEW]), share, BASES], 600, [6, 7])
    # Whole schedules show the raised rates, the rounding and the last two periods.
    for end in (serial(2019, 12, 31), serial(2019, 4, 10), serial(2022, 4, 10)):
        each(c, "AMORDEGRC", [10000], [serial(2019, 4, 10)], [end], [0, 1500], range(8), [0.15, 0.17, 0.2, 0.25, 0.3, 0.34, 0.45], [3])
    for bought in (serial(2007, 3, 15), serial(2008, 2, 29), serial(2008, 12, 31)):
        each(c, "AMORLINC", [1000000], [bought], [bought + later for later in (0, 1, 40, 300, 365, 366, 500, 1500)], [0], [0], [0.05], [1])


def term(c):
    """A settlement, a later maturity, a frequency and a basis."""
    settled = day(c, 2000, 2028)
    due = day(c, 2001, 2040)
    while due <= settled:
        due = day(c, 2001, 2040)
    if c.random.random() < 0.3:
        due = settled + c.random.choice([1, 2, 30, 90, 181, 182, 183, 365, 366, 367, 400, 731])
    return settled, due, c.random.choice([1, 2, 4]), c.random.choice([None, 0, 1, 2, 3, 4])


SETTLED = (["40588", "44197", "39493"], ["44926", "50000", *WRONG_DAYS])
DUE = (["40862", "44926", "46783"], ["44197", "40588", *WRONG_DAYS])


def coupons(c):
    for name in ("COUPDAYBS", "COUPDAYS", "COUPDAYSNC", "COUPNCD", "COUPNUM", "COUPPCD"):
        sample(c, name, lambda: list(term(c)), 500)
        c.product(name, [SETTLED, DUE, FREQUENCIES, BASES], 450, [3, 4])


def bonds(c):
    percent = lambda low, high: round(c.random.uniform(low, high), c.random.choice([2, 3, 4, 6]))
    for name, low, high in (("PRICE", 0, 0.15), ("YIELD", 60, 140)):
        def bond():
            settled, due, frequency, basis = term(c)
            return [settled, due, percent(0, 0.12), percent(low, high), c.random.choice([100, 100, 100, 105, 98.5]), frequency, basis]
        sample(c, name, bond, 600)
        worth = (["0.065", "0", "0.1"], ["-0.01", "-1", "2", *FEW]) if name == "PRICE" else (["95.04287", "100", "110"], ["0", "-5", "1000", *FEW])
        c.product(name, [SETTLED, DUE, (["0.0575", "0", "0.1"], ["-0.01", "1.5", *FEW]), worth, (["100", "105"], ["0", "-1", *FEW]),
                         FREQUENCIES, BASES], 600, [6, 7])
    # The search for a yield ends early, so its last digits tell the start and the number of steps.
    for count in (2, 3, 7, 20, 60):
        due = serial(2010 + count // 2, 7 if count % 2 else 1, 15)
        each(c, "YIELD", [serial(2010, 1, 15)], [due], [0, 0.05, 0.1], [60, 80, 95, 99.5, 100, 102, 125, 140], [100], [2], [4])
    for name in ("DURATION", "MDURATION"):
        def held():
            settled, due, frequency, basis = term(c)
            return [settled, due, percent(0, 0.12), percent(0, 0.15), frequency, basis]
        sample(c, name, held, 500)
        c.product(name, [SETTLED, DUE, (["0.08", "0"], ["-0.01", "1.5", *FEW]), (["0.09", "0"], ["-0.01", "-1", *FEW]), FREQUENCIES, BASES], 500,
                  [5, 6])


def odd_periods(c):
    """Bonds whose first or last interest period has another length."""
    percent = lambda low, high: round(c.random.uniform(low, high), 4)
    def month(value, count):
        date = EPOCH + datetime.timedelta(value)
        total = date.year * 12 + date.month - 1 + count
        return serial(total // 12, total % 12 + 1, date.day)
    def first(low, high):
        frequency = c.random.choice([1, 2, 4])
        start = day(c, 2000, 2022)
        coupon = month(start, 12 // frequency * c.random.choice([1, 1, 2, 3])) if c.random.random() < 0.3 else start + c.random.randint(20, 900)
        settled = start + c.random.randint(1, max(1, coupon - start - 1))
        due = month(coupon, 12 // frequency * c.random.randint(1, 30))
        return [settled, due, start, coupon, percent(0.01, 0.12), percent(low, high), 100, frequency, c.random.choice([None, 0, 1, 2, 3, 4])]
    def last(low, high):
        frequency = c.random.choice([1, 2, 4])
        paid = day(c, 2000, 2026)
        due = paid + c.random.randint(5, 900)
        return [paid + c.random.randint(1, due - paid - 1), due, paid, percent(0.01, 0.12), percent(low, high), 100, frequency,
                c.random.choice([None, 0, 1, 2, 3, 4])]
    sample(c, "ODDFPRICE", lambda: first(0.01, 0.12), 600)
    sample(c, "ODDFYIELD", lambda: first(80, 120), 600)
    sample(c, "ODDLPRICE", lambda: last(0.01, 0.12), 500)
    sample(c, "ODDLYIELD", lambda: last(80, 120), 500)
    coupon, redeemed = (["0.0785", "0.05"], ["0", "-0.01", *FEW]), (["100"], ["0", "-1", *FEW])
    early = [(["39763"], WRONG_DAYS), (["44256"], WRONG_DAYS), (["39736"], ["39763", "39800", *WRONG_DAYS]),
             (["39873"], ["39763", "39874", "39700", *WRONG_DAYS])]
    late = [(["39485"], ["39370", "39300", *WRONG_DAYS]), (["39614"], ["39485", *WRONG_DAYS]), (["39370"], ["39485", "39614", *WRONG_DAYS])]
    for name, days in (("ODDFPRICE", early), ("ODDFYIELD", early), ("ODDLPRICE", late), ("ODDLYIELD", late)):
        worth = (["0.0625", "0"], ["-0.01", "-1", *FEW]) if name.endswith("PRICE") else (["98", "84.5"], ["0", "-1", *FEW])
        c.product(name, [*days, coupon, worth, redeemed, FREQUENCIES, BASES], 450)
    # A first payment at a month end counts the time to it differently in a long first period.
    for coupon in (serial(2013, 1, 31), serial(2013, 2, 28), serial(2012, 2, 29), serial(2013, 4, 30), serial(2013, 8, 30)):
        for issued, frequency in itertools.product((coupon - 1000, coupon - 365, coupon - 61), (1, 2, 4)):
            settled = [value for value in range(issued + 1, coupon, 69)]
            each(c, "ODDFPRICE", settled, [month(coupon, 24)], [issued], [coupon], [0.05], [0.2], [100], [frequency], [4])
    # The payments counted back from the maturity must not start before 1900.
    each(c, "ODDLPRICE", [39485], [39614], [1, 60, 61, 62, 75, 121, 182, 400], [0.0785], [0.0625], [100], [1, 2, 4], [0, 1])


def discounts(c):
    """Interest paid or discounted once, and treasury bills."""
    number = lambda low, high: round(c.random.uniform(low, high), c.random.choice([0, 2, 4]))
    def accrued():
        issued = day(c, 2000, 2025)
        args = [issued, issued + c.random.randint(1, 800), issued + c.random.randint(1, 1500), round(c.random.uniform(0.01, 0.12), 4),
                c.random.choice([1000, 1000, 5000, 100]), c.random.choice([1, 2, 4]), c.random.choice([0, 1, 2, 3, 4]), c.random.choice(["TRUE", "FALSE"])]
        return args[:c.random.choice([6, 7, 8, 8])]
    sample(c, "ACCRINT", accrued, 800)
    flag = (["TRUE", "FALSE"], ["0", "1", "", '"x"', "2"])
    rate, par = (["0.1", "0.05"], ["0", "-0.1", "2", *FEW]), (["1000", "5000"], ["0", "-1", *FEW])
    c.product("ACCRINT", [(["39508"], ["39569", *WRONG_DAYS]), (["39691"], ["39508", *WRONG_DAYS]), (["39569"], ["39508", *WRONG_DAYS]), rate, par,
                          FREQUENCIES, BASES, flag], 800, [6, 7, 8])
    for first in (serial(2010, 3, 15), serial(2010, 8, 31), serial(2012, 2, 29)):
        for issued, later in itertools.product((first - 700, first - 100), (-5, 0, 1, 100, 390)):
            each(c, "ACCRINT", [issued], [first], [first + later], [0.1], [1000], [1, 2, 4], [0, 1, 2, 3, 4], ["TRUE", "FALSE"])
    c.product("ACCRINTM", [(["39539", "44197"], WRONG_DAYS), (["44926", "39614"], ["39539", "44197", *WRONG_DAYS]), rate, par, BASES], 500, [4, 5])
    sample(c, "ACCRINTM", lambda: [*term(c)[:2], number(0, 1), 1000, c.random.choice([0, 1, 2, 3, 4])], 250)
    price = (["97.975", "1000000", "95"], ["0", "-1", *FEW])
    paid = (["100", "1014420", "105"], ["0", "-1", *FEW])
    cut = (["0.0575", "0.0525", "0"], ["-0.01", "1", "2", "50", *FEW])
    for name, left, right, low, high in (("DISC", price, paid, 50, 120), ("INTRATE", price, paid, 50, 120), ("RECEIVED", price, cut, 0, 0.3),
                                         ("PRICEDISC", cut, paid, 50, 120), ("YIELDDISC", price, paid, 50, 120)):
        def once():
            settled, due, _, basis = term(c)
            first = number(0, 0.3) if name == "PRICEDISC" else number(50, 120)
            return [settled, due, first, round(c.random.uniform(low, high), 4), basis]
        sample(c, name, once, 350)
        c.product(name, [SETTLED, DUE, left, right, BASES], 450, [4, 5])
    for name, low, high in (("PRICEMAT", 0, 0.15), ("YIELDMAT", 60, 130)):
        def matured():
            settled, due, _, basis = term(c)
            return [settled, due, settled - c.random.randint(0, 900), round(c.random.uniform(0, 0.12), 4), round(c.random.uniform(low, high), 4), basis]
        sample(c, name, matured, 400)
        c.product(name, [(["39493"], WRONG_DAYS), (["39551"], ["39493", *WRONG_DAYS]), (["39397"], ["39493", "39600", *WRONG_DAYS]),
                         (["0.061", "0"], ["-0.01", *FEW]), cut if name == "PRICEMAT" else (["100.0123", "95"], ["0", "-1", *FEW]), BASES], 450, [5, 6])
    def bill(low, high):
        settled = day(c, 2000, 2030)
        return [settled, settled + c.random.choice([1, 30, 90, 91, 181, 182, 183, 184, 270, 364, 365, 366, c.random.randint(1, 370)]),
                round(c.random.uniform(low, high), 4)]
    near = (["39721", "39600"], ["39903", "39904", "39905", "39538", *WRONG_DAYS])
    for name, low, high in (("TBILLEQ", 0.001, 0.2), ("TBILLPRICE", 0.001, 0.2), ("TBILLYIELD", 80, 100)):
        sample(c, name, lambda: bill(low, high), 400)
        c.product(name, [(["39538"], WRONG_DAYS), near, (["98.45", "100"], ["0", "-1", "200", *FEW]) if name == "TBILLYIELD" else
                         (["0.0914", "0.09"], ["0", "-0.1", "1", "2", "5", *FEW])], 350)


def month_ends(c):
    """Settlements at the end of months, for payments on the last days of a month. A short month cuts such a day."""
    dues = ((2011, 10, 30), (2014, 12, 31), (2014, 9, 28), (2015, 8, 30), (2016, 2, 29), (2015, 2, 28), (2012, 8, 29), (2014, 4, 30), (2021, 5, 31))
    for year, month, day in dues:
        due = serial(year, month, day)
        for frequency in (4, 2, 1):
            for back in range(1, 7 if frequency == 4 else 4):
                before, at = divmod(year * 12 + month - 1 - 12 // frequency * back, 12)
                last = calendar.monthrange(before, at + 1)[1]
                for settled in sorted({min(day, last) for day in (27, 28, 29, 30, 31)}):
                    dates = [serial(before, at + 1, settled), due]
                    for basis in range(5):
                        for name in ("COUPDAYS", "COUPDAYBS", "COUPDAYSNC"):
                            each(c, name, *([value] for value in (*dates, frequency, basis)))
                        if back in (1, 3):
                            each(c, "PRICE", *([value] for value in (*dates, 0.05, 0.065, 100, frequency, basis)))
                            each(c, "YIELD", *([value] for value in (*dates, 0.05, 98.5, 100, frequency, basis)))
                    each(c, "DURATION", *([value] for value in (*dates, 0.05, 0.065, frequency, 1)))
                    each(c, "COUPNUM", *([value] for value in (*dates, frequency, 1)))


def accruals(c):
    """Interest that accrues over odd periods, with payments on the last days of a month."""
    def ends(year, month):
        last = calendar.monthrange(year, month)[1]
        return [serial(year, month, day) for day in (1, 27, 28, 29, 30, 31) if day <= last]

    firsts = ((2011, 8, 30), (2014, 5, 30), (2016, 2, 29), (2015, 2, 28), (2012, 11, 29), (2014, 12, 31), (2013, 8, 28), (2010, 5, 31))
    for year, month, day in firsts:
        first = serial(year, month, day)
        for frequency in (4, 2, 1):
            months = 12 // frequency
            for issued in (-1, -2, -3, -5):
                before, at = divmod(year * 12 + month - 1 + issued * months + 1, 12)
                for issue in ends(before, at + 1)[1::2]:
                    for later in (-1, 1, 3):
                        on, where = divmod(year * 12 + month - 1 + later * months + 1, 12)
                        settled = serial(on, where + 1, 30)
                        for basis in range(5):
                            for every in ("TRUE", "FALSE"):
                                if settled > issue:
                                    each(c, "ACCRINT", [issue], [first], [settled], [0.1], [1000], [frequency], [basis], [every])
            # The same days as the last regular payment of a bond, and as the first one.
            for odd in (1, 2, 4, 7):
                on, where = divmod(year * 12 + month - 1 + odd, 12)
                for due in ends(on, where + 1)[1::2]:
                    for basis in range(5):
                        each(c, "ODDLPRICE", [first + 9, due - 5], [due], [first], [0.05], [0.065], [100], [frequency], [basis])
                        each(c, "ODDLYIELD", [first + 9], [due], [first], [0.05], [98.5], [100], [frequency], [basis])
            on, where = divmod(year * 12 + month - 1 + 24, 12)
            due = serial(on, where + 1, day if day < 28 or day != calendar.monthrange(year, month)[1] else 31)
            for issued in (1, 2, 4, 7, 13):
                before, at = divmod(year * 12 + month - 1 - issued, 12)
                for issue in ends(before, at + 1)[1::2]:
                    for basis in range(5):
                        each(c, "ODDFPRICE", [issue + 4, first - 5], [due], [issue], [first], [0.05], [0.065], [100], [frequency], [basis])


def unsettled_rates(c):
    """Rates next to nothing and to -100 %, where the end of the search decides the result."""
    for quarters in range(4, 130, 3):
        for present in (1000, -250000):
            each(c, "RATE", [quarters / 4], [0], [present])
    for guess in (0, 0.01, 0.1, 0.3, 0.5, 1, 2, 3, -0.5, -0.9):
        each(c, "RATE", [5, 11, 12, 16, 20, 24, 24.5, 26, 120], [0], [1000], [0], [0], [guess])
        each(c, "RATE", [120, 24], [3, -1.5, 0], [5000], [-1000], [0, 1], [guess])
    for periods, payment, present, future in ((5, -300, 1000, 500), (10, -100, 1000, 0), (4, -250, 1000, 0), (12, -100, 1200, 0), (360, -10, 3600, 0), (5, -200, 1000, 0)):
        each(c, "RATE", [periods], [payment], [present], [future], [0, 1], [0.1, 0.05, 0.2])


def broken_periods(c):
    """Depreciation that starts within a period, and bonds so long that a power leaves the range of numbers."""
    times = [quarters / 4 for quarters in range(13)]
    for factor in (0, 0.5, 1, 1.5, 2, 4):
        for start, end in itertools.combinations_with_replacement(times, 2):
            each(c, "VDB", [33953.65], [1000], [3], [start], [end], [factor], ["FALSE"])
    for start in (0.1, 0.5, 1.3, 2.9, 4.5):
        each(c, "VDB", [10000], [0, 300, 7500, 10000], [5, 5.5], [start], [start + 0.05, start + 0.5, 5], [1, 2], ["FALSE", "TRUE"])
    for name in ("PRICE", "DURATION", "MDURATION"):
        worth = [[0.08], [0.02, 0.09, 0.5]] + ([[100]] if name == "PRICE" else [])
        each(c, name, [40588], [2958465, 2958101, 2000000, 1000000, 400000], *worth, [1, 2, 4])


GROUPS = (annuities, flows, depreciation, coupons, bonds, odd_periods, discounts, month_ends, accruals, unsettled_rates, broken_periods)
