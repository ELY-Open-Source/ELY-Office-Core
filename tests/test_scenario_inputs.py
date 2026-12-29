import posixpath
import unittest
from io import BytesIO
from xml.etree import ElementTree as ET
from zipfile import ZipFile

from make_scenarios import samples


class ScenarioInputs(unittest.TestCase):
    def test_content_types_and_reachable_parts(self):
        for name, data in samples().items():
            with self.subTest(name=name), ZipFile(BytesIO(data)) as archive:
                self.assertIsNone(archive.testzip())
                names = set(archive.namelist())
                self.assertEqual(len(names), len(archive.infolist()))
                for part in archive.infolist():
                    self.assertEqual(part.create_system, 0)
                    self.assertEqual(part.date_time, (1980, 1, 1, 0, 0, 0))
                types = ET.fromstring(archive.read("[Content_Types].xml"))
                rel_type, = types.findall("{*}Default")
                self.assertEqual(rel_type.get("Extension"), "rels")
                self.assertEqual(rel_type.get("ContentType"), "application/vnd.openxmlformats-package.relationships+xml")
                parts = [item.attrib["PartName"] for item in types.findall("{*}Override")]
                payloads = {p for p in names if not p.endswith(".rels") and p != "[Content_Types].xml"}
                self.assertCountEqual(parts, ["/" + p for p in payloads])
                reached = {"[Content_Types].xml"}
                pending = [""]
                external = []
                while pending:
                    folder, filename = posixpath.split(pending.pop())
                    path = posixpath.join(folder, "_rels", filename + ".rels")
                    if path not in names:
                        continue
                    reached.add(path)
                    links = ET.fromstring(archive.read(path))
                    self.assertEqual(len({r.attrib["Id"] for r in links}), len(links))
                    for link in links:
                        target = link.attrib["Target"]
                        if link.get("TargetMode") == "External":
                            external.append(target)
                            continue
                        self.assertEqual(link.get("TargetMode", "Internal"), "Internal")
                        destination = posixpath.normpath(posixpath.join(folder, target))
                        self.assertIn(destination, payloads)
                        if destination not in reached:
                            pending.append(destination)
                            reached.add(destination)
                self.assertEqual(reached, names)
                linked = name in {"analysis.xlsx", "analysis-no-cache.xlsx"}
                self.assertEqual(external, ["rates.xlsx"] if linked else [])
