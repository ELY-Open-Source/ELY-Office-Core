"""Lists which cells the charts of ODS workbooks show in another program, through its documented Python interface.

Usage: ods_chart_witness.py <folder>. An office that listens on port 2002 must be running."""
import sys
import time
from pathlib import Path

import uno
from com.sun.star.beans import PropertyValue


def value(name, v):
    found = PropertyValue()
    found.Name, found.Value = name, v
    return found


def connect():
    local = uno.getComponentContext()
    resolver = local.ServiceManager.createInstanceWithContext("com.sun.star.bridge.UnoUrlResolver", local)
    for _ in range(60):
        try:
            return resolver.resolve("uno:socket,host=127.0.0.1,port=2002;urp;StarOffice.ComponentContext")
        except Exception:
            time.sleep(1)
    sys.exit("no office")


def shown(chart):
    document = chart.EmbeddedObject
    for system in document.getFirstDiagram().getCoordinateSystems():
        names = system.getAxisByDimension(0, 0).getScaleData().Categories
        names = names.getValues().getSourceRangeRepresentation() if names else ""
        for kind in system.getChartTypes():
            for series in kind.getDataSeries():
                for part in series.getDataSequences():
                    data = part.getValues()
                    label = part.getLabel()
                    yield (data.getSourceRangeRepresentation(), label.getSourceRangeRepresentation() if label else "",
                           names, [round(v, 6) for v in data.getNumericalData()])


context = connect()
desktop = context.ServiceManager.createInstanceWithContext("com.sun.star.frame.Desktop", context)
for path in sorted(Path(sys.argv[1]).glob("*.ods")):
    document = desktop.loadComponentFromURL(path.resolve().as_uri(), "_blank", 0, (value("Hidden", True),))
    if document is None:
        print("WITNESS", path.stem, "cannot be opened", sep="\t")
        continue
    try:
        sheets = document.Sheets
        for at in range(sheets.Count):
            sheet = sheets.getByIndex(at)
            shapes = {}
            for index in range(sheet.DrawPage.Count):
                shape = sheet.DrawPage.getByIndex(index)
                if shape.supportsService("com.sun.star.drawing.OLE2Shape"):
                    anchor = shape.Anchor
                    cell = anchor.getCellAddress() if anchor.supportsService("com.sun.star.sheet.SheetCell") else None
                    place = f"{cell.Row}:{cell.Column}" if cell else "page"
                    shapes[shape.PersistName] = (place, shape.Size.Width, shape.Size.Height)
            for name in sheet.Charts.ElementNames:
                chart = sheet.Charts.getByName(name)
                for cells, label, names, numbers in shown(chart):
                    print("WITNESS", path.stem, sheet.Name, shapes.get(name), cells, label, names, numbers, sep="\t")
    finally:
        document.close(True)
