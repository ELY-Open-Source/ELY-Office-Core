"""Inputs where calendars and arguments are special, asked for every function of dates and bonds. Nothing here is random."""
import itertools

from excel_money import serial

BASES = range(5)
FREQUENCIES = (1, 2, 4)
# The same days as serials of a workbook that counts from 1904.
SHIFT = 1462
UNITS = ('"d"', '"m"', '"y"', '"ym"', '"md"', '"yd"')
COUPONS = ("COUPDAYBS", "COUPDAYS", "COUPDAYSNC", "COUPNCD", "COUPNUM", "COUPPCD")


def single(day):
    """Every function of one date."""
    for name in ("YEAR", "MONTH", "DAY", "ISOWEEKNUM", "HOUR"):
        yield name, [day]
    for kind in (1, 2, 3, 12, 17):
        yield "WEEKDAY", [day, kind]
    for kind in (1, 2, 15, 21):
        yield "WEEKNUM", [day, kind]
    for months in (-48, -13, -12, -1, 0, 1, 2, 11, 12, 48):
        yield "EDATE", [day, months]
        yield "EOMONTH", [day, months]
    for days in (-23, -5, -1, 0, 1, 5, 23):
        yield "WORKDAY", [day, days]
        yield "WORKDAY.INTL", [day, days, 7]


def pair(first, last):
    """Every function of two dates, with each way to count days and payments."""
    yield "DAYS", [last, first]
    yield "NETWORKDAYS", [first, last]
    yield "NETWORKDAYS.INTL", [first, last, 7]
    for unit in UNITS:
        yield "DATEDIF", [first, last, unit]
    for european in ("TRUE", "FALSE"):
        yield "DAYS360", [first, last, european]
    yield "XNPV", [0.1, "{-100,110}", f"{{{first},{last}}}"]
    yield "XIRR", ["{-100,110}", f"{{{first},{last}}}"]
    yield "TBILLEQ", [first, last, 0.05]
    yield "TBILLPRICE", [first, last, 0.05]
    yield "TBILLYIELD", [first, last, 98.5]
    for basis in BASES:
        yield "YEARFRAC", [first, last, basis]
        yield "DISC", [first, last, 97, 100, basis]
        yield "INTRATE", [first, last, 97, 100, basis]
        yield "RECEIVED", [first, last, 1000, 0.05, basis]
        yield "PRICEDISC", [first, last, 0.05, 100, basis]
        yield "YIELDDISC", [first, last, 97, 100, basis]
        yield "ACCRINTM", [first, last, 0.1, 1000, basis]
        yield "PRICEMAT", [first + 1, last, first, 0.06, 0.05, basis]
        yield "YIELDMAT", [first + 1, last, first, 0.06, 98.5, basis]
        if basis != 2:
            yield "AMORDEGRC", [10000, first, last, 300, 1, 0.15, basis]
            yield "AMORLINC", [10000, first, last, 300, 1, 0.15, basis]
    for frequency, basis in itertools.product(FREQUENCIES, BASES):
        for name in COUPONS:
            yield name, [first, last, frequency, basis]
        yield "PRICE", [first, last, 0.05, 0.065, 100, frequency, basis]
        yield "YIELD", [first, last, 0.05, 98.5, 100, frequency, basis]
        yield "DURATION", [first, last, 0.05, 0.065, frequency, basis]
        yield "MDURATION", [first, last, 0.05, 0.065, frequency, basis]
        yield "ACCRINT", [first, last, last + 40, 0.1, 1000, frequency, basis]
        yield "ACCRINT", [first, last, last - 3, 0.1, 1000, frequency, basis]
        yield "ODDLPRICE", [first + 1, last, first, 0.05, 0.065, 100, frequency, basis]
        yield "ODDLYIELD", [first + 1, last, first, 0.05, 98.5, 100, frequency, basis]


def odd_first(issued, paid, due):
    for frequency, basis in itertools.product(FREQUENCIES, BASES):
        yield "ODDFPRICE", [issued + 1, due, issued, paid, 0.05, 0.065, 100, frequency, basis]
        yield "ODDFYIELD", [issued + 1, due, issued, paid, 0.05, 98.5, 100, frequency, basis]


def ask(c, cases):
    for name, args in cases:
        c.call(name, [str(arg) for arg in args], (1, 1))


def days(c, singles, pairs, bonds, shift=0):
    for day in singles:
        ask(c, single(day - shift))
    for first, last in pairs:
        ask(c, pair(first - shift, last - shift))
    for issued, paid, due in bonds:
        ask(c, odd_first(issued - shift, paid - shift, due - shift))


def leaps():
    around = [serial(*day) for day in ((2019, 2, 28), (2020, 2, 28), (2020, 2, 29), (2020, 3, 1), (2021, 2, 28), (2021, 3, 1), (2024, 2, 29))]
    century = [serial(*day) for day in ((2000, 2, 29), (2100, 2, 28), (2100, 3, 1))]
    pairs = list(itertools.combinations(around, 2)) + list(itertools.combinations(century, 2))
    bonds = [(issued, paid, serial(year, 2, 29)) for paid, year in ((serial(2020, 2, 29), 2024), (serial(2021, 2, 28), 2024), (serial(2024, 2, 29), 2030))
             for issued in (paid - 20, paid - 200, paid - 366, paid - 800)]
    return around + century, pairs, bonds


def januaries():
    starts = [serial(year, 1, day) for year in (2019, 2020) for day in (29, 30, 31)]
    ends = [serial(*day) for day in ((2020, 2, 28), (2020, 2, 29), (2020, 7, 30), (2020, 7, 31), (2021, 1, 29), (2021, 1, 30), (2021, 2, 28), (2023, 10, 31))]
    bonds = [(issued, serial(2021, 1, day), serial(2024, 1, day)) for day in (29, 30, 31)
             for issued in (serial(2020, 10, 31), serial(2020, 2, 29), serial(2019, 1, 30))]
    return starts + ends, [pair for pair in itertools.product(starts, ends) if pair[0] < pair[1]], bonds


def leap_days(c):
    days(c, *leaps())


def january_ends(c):
    days(c, *januaries())


def epochs(c):
    """The special days again, as a workbook writes them that counts from 1904."""
    days(c, *leaps(), SHIFT)
    days(c, *januaries(), SHIFT)


def first_days(c):
    """Before 1 March 1900 Excel counts a day that never was. In the other system these are the first days of 1904."""
    low = (0, 1, 2, 31, 58, 59, 60, 61, 62, 366)
    pairs = list(itertools.combinations((0, 1, 31, 59, 60, 61, 366), 2)) + [(day, 40000) for day in low]
    bonds = [(issued, paid, paid + 731) for issued, paid in ((0, 31), (1, 59), (1, 60), (31, 61), (59, 200), (60, 366))]
    days(c, low, pairs, bonds)


# One plain question for each function, with the places of its counts and amounts.
PLAIN = {
    "DATE": ("2021,3,31", ()), "DATEVALUE": ('"2021-01-31"', ()), "YEAR": ("44227", ()), "MONTH": ("44227", ()), "DAY": ("44227", ()),
    "ISOWEEKNUM": ("44227", ()), "WEEKDAY": ("44227,2", (1,)), "WEEKNUM": ("44227,2", (1,)), "DAYS": ("44286,44227", ()),
    "DAYS360": ("44227,44286,FALSE", ()), "DATEDIF": ('44227,44286,"d"', ()), "EDATE": ("44227,1", (1,)), "EOMONTH": ("44227,1", (1,)),
    "WORKDAY": ("44227,5,44230", (1,)), "WORKDAY.INTL": ("44227,5,1,44230", (1, 2)), "NETWORKDAYS": ("44227,44286,44230", ()),
    "NETWORKDAYS.INTL": ("44227,44286,1,44230", (2,)), "YEARFRAC": ("44227,44286,1", (2,)), "COUPDAYBS": ("44227,45000,2,1", (2, 3)),
    "COUPDAYS": ("44227,45000,2,1", (2, 3)), "COUPDAYSNC": ("44227,45000,2,1", (2, 3)), "COUPNCD": ("44227,45000,2,1", (2, 3)),
    "COUPNUM": ("44227,45000,2,1", (2, 3)), "COUPPCD": ("44227,45000,2,1", (2, 3)), "PRICE": ("44227,45000,0.05,0.06,100,2,1", (2, 3, 4, 5, 6)),
    "YIELD": ("44227,45000,0.05,98,100,2,1", (2, 3, 4, 5, 6)), "DURATION": ("44227,45000,0.05,0.06,2,1", (2, 3, 4, 5)),
    "MDURATION": ("44227,45000,0.05,0.06,2,1", (2, 3, 4, 5)), "DISC": ("44227,45000,97,100,1", (2, 3, 4)), "INTRATE": ("44227,45000,97,100,1", (2, 3, 4)),
    "RECEIVED": ("44227,45000,1000,0.05,1", (2, 3, 4)), "PRICEDISC": ("44227,45000,0.05,100,1", (2, 3, 4)), "YIELDDISC": ("44227,45000,97,100,1", (2, 3, 4)),
    "PRICEMAT": ("44227,45000,44000,0.05,0.06,1", (3, 4, 5)), "YIELDMAT": ("44227,45000,44000,0.05,98,1", (3, 4, 5)),
    "ACCRINT": ("44227,44400,44300,0.1,1000,2,1,TRUE", (3, 4, 5, 6)), "ACCRINTM": ("44227,45000,0.1,1000,1", (2, 3, 4)),
    "TBILLEQ": ("44227,44400,0.05", (2,)), "TBILLPRICE": ("44227,44400,0.05", (2,)), "TBILLYIELD": ("44227,44400,98", (2,)),
    "ODDFPRICE": ("44000,45291,43900,44196,0.05,0.06,100,2,1", (4, 5, 6, 7, 8)), "ODDFYIELD": ("44000,45291,43900,44196,0.05,98,100,2,1", (4, 5, 6, 7, 8)),
    "ODDLPRICE": ("44227,44400,44100,0.05,0.06,100,2,1", (3, 4, 5, 6, 7)), "ODDLYIELD": ("44227,44400,44100,0.05,98,100,2,1", (3, 4, 5, 6, 7)),
    "AMORDEGRC": ("10000,44000,44227,300,1,0.15,1", (0, 3, 4, 5, 6)), "AMORLINC": ("10000,44000,44227,300,1,0.15,1", (0, 3, 4, 5, 6)),
    "XNPV": ("0.1,{-100,110},{44000,44400}", (0,)), "XIRR": ("{-100,110},{44000,44400},0.1", (2,)),
}


def parts(text):
    """The arguments, where a comma inside of braces separates nothing."""
    found, depth = [""], 0
    for char in text:
        depth += (char == "{") - (char == "}")
        if char == "," and not depth:
            found.append("")
        else:
            found[-1] += char
    return found


def empty_or_text(c):
    """Each argument in turn is missing, an empty cell, or a text that is or is not a number or a date."""
    for name, (plain, _) in PLAIN.items():
        args = parts(plain)
        for place in range(len(args)):
            for other in ("", "D!B5", "D!B6", '""', '" "', '"abc"', f'"{args[place].strip(chr(34))}"', '"1/31/2021"', '"2021-03-31"', "D!B3", "D!B2", "TRUE"):
                if "{" not in other:
                    c.call(name, [*args[:place], other, *args[place + 1:]], (1, 1))


def zero_or_negative(c):
    """Each date, count, rate and amount in turn is zero, negative or broken."""
    for name, (plain, numbers) in PLAIN.items():
        args = parts(plain)
        for place in range(len(args)):
            pool = ("0", "-1", "-0.5", "0.5", "-3", "1.999", "-1E-9", "3", "12") if place in numbers else ("0", "-1", "-0.5", "0.5", "44227.99", "2958465", "2958466")
            if args[place][0] not in '"{':
                for other in pool:
                    c.call(name, [*args[:place], other, *args[place + 1:]], (1, 1))


def free_days(c):
    """One holiday written into the formula counts in another way than a list, and a text in a cell than a typed one."""
    weekends = (1, 2, 3, 4, 5, 6, 7, 11, 12, 13, 14, 15, 16, 17, '"0000000"', '"1000000"', '"1111100"', '"0000011"', '"0011000"', '"1111110"')
    # Two weeks from Sunday on, alone and in lists.
    alone = [str(day) for day in range(44227, 44241)]
    lists = [f"{{{day},{day + 5}}}" for day in range(44227, 44234)] + ["{44228,44228}", "{44228}", "D!N1", "D!N1:N8", '"44230"', "44230.9", "DATE(2021,2,1)"]
    for weekend, holidays in itertools.product(weekends, ["", *alone, *lists]):
        for first, last in ((44227, 44286), (44286, 44227)):
            c.call("NETWORKDAYS.INTL", [str(first), str(last), str(weekend), holidays], (1, 1))
        c.call("WORKDAY.INTL", ["44227", "9", str(weekend), holidays], (1, 1))
    for holidays in (*alone, *lists):
        c.call("NETWORKDAYS", ["44227", "44286", holidays], (1, 1))
        c.call("WORKDAY", ["44227", "9", holidays], (1, 1))


GROUPS = (leap_days, january_ends, epochs, first_days, empty_or_text, zero_or_negative, free_days)
