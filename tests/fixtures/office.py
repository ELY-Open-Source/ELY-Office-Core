from io import BytesIO
from struct import pack
from xml.etree import ElementTree as ET
from zipfile import ZipFile, ZipInfo
from zlib import compress, crc32

LABELS = {
    "contract_header": "服务合同样本",
    "contract_subject": "年度技术支持与交付服务合同",
    "contract_old": "初验阶段",
    "contract_new": "终验阶段",
    "contract_comment": "请核对应付金额与合同正文一致",
    "contract_footnote": "本文金额单位均为人民币元",
    "contract_target": "本期应付金额",
    "contract_control": "对照参考金额",
    "contract_row": "序号",
    "contract_entry": "交付事项",
    "contract_item": "标准交付项",
    "group_label": "分组",
    "qty_label": "数量",
    "price_label": "单价（分）",
    "amount_label": "金额（分）",
    "total_label": "合计金额（分）",
    "rate_label": "外链基准汇率",
    "show_first": "季度演示概览",
    "show_second": "现场互动计分",
    "show_note": "仅演讲者可见，先讲动画再播视频",
    "show_effect": "核心亮点",
    "order_label": "样本单号",
    "font_probe": "字形回退与断行测量样本",
}


def rgb_png(width, height, pixels):
    def chunk(kind, data):
        return pack(">I", len(data)) + kind + data + pack(">I", crc32(kind + data))

    header = pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    stride = width * 3
    rows = b"".join(b"\0" + pixels[i:i + stride] for i in range(0, len(pixels), stride))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
            + chunk(b"IDAT", compress(rows, level=0)) + chunk(b"IEND", b""))


def relationships(*rows):
    root = ET.Element("Relationships", xmlns="http://schemas.openxmlformats.org/package/2006/relationships")
    for identifier, kind, target, *mode in rows:
        if "://" not in kind:
            kind = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/" + kind
        rel = ET.SubElement(root, "Relationship", Id=identifier, Type=kind, Target=target)
        if mode:
            rel.set("TargetMode", mode[0])
    return ET.tostring(root, encoding="unicode")


def package(parts, types, comment=b""):
    root = ET.Element("Types", xmlns="http://schemas.openxmlformats.org/package/2006/content-types")
    ET.SubElement(root, "Default", Extension="rels",
                  ContentType="application/vnd.openxmlformats-package.relationships+xml")
    for name, content_type in sorted(types.items()):
        ET.SubElement(root, "Override", PartName="/" + name, ContentType=content_type)
    output = BytesIO()
    with ZipFile(output, "w") as archive:
        files = {"[Content_Types].xml": ET.tostring(root, encoding="utf-8"), **parts}
        for name, data in sorted(files.items()):
            entry = ZipInfo(name)
            entry.create_system = 0
            archive.writestr(entry, data)
        archive.comment = comment
    return output.getvalue()
