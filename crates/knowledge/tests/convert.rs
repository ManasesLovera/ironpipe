//! Conversion of every supported format, including malformed input.
#![allow(clippy::unwrap_used)]

use std::io::{Cursor, Write};

use ironpipe_knowledge::{KnowledgeError, convert};
use zip::write::{SimpleFileOptions, ZipWriter};

const MIB: usize = 1024 * 1024;

fn zip(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in parts {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(content.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn docx(body: &str) -> Vec<u8> {
    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="w" xmlns:mc="mc"><w:body>{body}</w:body></w:document>"#
    );
    zip(&[
        ("word/document.xml", &document),
        ("word/header1.xml", "<w:hdr><w:t>header</w:t></w:hdr>"),
    ])
}

fn markdown_of(filename: &str, bytes: &[u8]) -> String {
    convert(filename, bytes).unwrap().markdown
}

fn error_of(filename: &str, bytes: &[u8]) -> KnowledgeError {
    convert(filename, bytes).unwrap_err()
}

#[test]
fn plain_formats_drop_the_bom_and_report_their_format() {
    for (filename, format) in [
        ("a.md", "markdown"),
        ("a.MARKDOWN", "markdown"),
        ("dir/a.Txt", "text"),
    ] {
        let converted = convert(filename, "\u{feff}# Héllo\n".as_bytes()).unwrap();
        assert_eq!(converted.markdown, "# Héllo\n");
        assert_eq!(converted.format, format);
    }
}

#[test]
fn invalid_utf8_is_rejected() {
    for filename in ["a.md", "a.txt", "a.csv"] {
        assert_eq!(
            error_of(filename, &[b'a', 0xff]),
            KnowledgeError::InvalidUtf8
        );
    }
}

#[test]
fn unsupported_extensions_name_the_file_without_its_path() {
    for filename in ["/home/me/a.pdf", r"C:\Users\me\a.pdf"] {
        let message = error_of(filename, b"x").to_string();
        assert!(message.starts_with("a.pdf is not"), "{message}");
    }
    assert!(matches!(
        error_of("md", b"x"),
        KnowledgeError::UnsupportedType { .. }
    ));
}

#[test]
fn csv_handles_quoting_and_ragged_rows() {
    let csv = "\u{feff}name,note\r\n\"Doe, J\",\"say \"\"hi\"\"\"\r\n\r\na|b\\,\"one\r\ntwo\nthree\",extra\nlast";
    assert_eq!(
        markdown_of("a.csv", csv.as_bytes()),
        "| name | note |  |\n\
         | --- | --- | --- |\n\
         | Doe, J | say \"hi\" |  |\n\
         | a\\|b\\\\ | one<br>two<br>three | extra |\n\
         | last |  |  |\n"
    );
    assert_eq!(convert("a.csv", b"").unwrap().markdown, "");
    assert_eq!(markdown_of("a.csv", b"\n\n"), "");
    assert_eq!(
        markdown_of("a.csv", b"a,\n\"open"),
        "| a |  |\n| --- | --- |\n| open |  |\n"
    );
}

#[test]
fn csv_padding_cannot_exhaust_memory() {
    let csv = format!("{}\n{}", ",".repeat(100_000), "a\n".repeat(100_000));
    assert_eq!(error_of("a.csv", csv.as_bytes()), KnowledgeError::TooLarge);
}

#[test]
fn docx_converts_headings_lists_tables_and_text() {
    let paragraph = |style: &str, text: &str| {
        format!(
            r#"<w:p><w:pPr><w:pStyle w:val="{style}"/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
        )
    };
    let body = [
        paragraph("Heading1", "Title"),
        paragraph("Heading6", "Deep"),
        r#"<w:p><w:pPr><w:tabs><w:tab w:val="left"/></w:tabs></w:pPr><w:r><w:t xml:space="preserve">A &amp; </w:t></w:r><w:r><w:t>&lt;B&#62;&#x43;</w:t><w:tab/><w:t>D</w:t><w:br/><w:t><![CDATA[<E>]]></w:t></w:r></w:p>"#.to_owned(),
        r#"<w:p><w:pPr><w:numPr><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>one</w:t></w:r></w:p>"#.to_owned(),
        paragraph("ListParagraph", "two"),
        r#"<w:p><w:pPr><w:pStyle w:val="ListParagraph"/><w:numPr><w:numId w:val="0"/></w:numPr></w:pPr><w:r><w:t>plain</w:t></w:r></w:p>"#.to_owned(),
        "<w:p/>".to_owned(),
        "<w:tbl><w:tr><w:tc><w:p><w:r><w:t>k</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>v|w</w:t></w:r></w:p></w:tc></w:tr>\
         <w:tr><w:tc><w:p><w:r><w:t>x</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>nested</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:tc></w:tr></w:tbl>".to_owned(),
        r#"<w:p><w:r><mc:AlternateContent><mc:Choice><w:txbxContent><w:p><w:r><w:t>box</w:t></w:r></w:p></w:txbxContent></mc:Choice><mc:Fallback><w:t>fallback</w:t></mc:Fallback></mc:AlternateContent><w:t>end</w:t></w:r></w:p>"#.to_owned(),
    ]
    .concat();
    let converted = convert("a.DOCX", &docx(&body)).unwrap();
    assert_eq!(converted.format, "docx");
    assert_eq!(
        converted.markdown,
        "# Title\n\n###### Deep\n\nA & <B>C\tD\n<E>\n\n- one\n- two\n\nplain\n\n\
         | k | v\\|w |\n| --- | --- |\n| x<br>nested |  |\n\nend"
    );
}

fn workbook(rels: Option<&str>, extra: &[(&str, &str)]) -> Vec<u8> {
    let mut parts = vec![(
        "xl/workbook.xml",
        r#"<workbook xmlns:r="r"><sheets><sheet name="A &amp; B" sheetId="1" r:id="rId2"/><sheet name="Empty" sheetId="2" r:id="rId1"/></sheets></workbook>"#,
    )];
    if let Some(rels) = rels {
        parts.push(("xl/_rels/workbook.xml.rels", rels));
    }
    parts.extend_from_slice(extra);
    zip(&parts)
}

const RELS: &str = r#"<Relationships><Relationship Id="rId1" Target="/xl/worksheets/empty.xml"/><Relationship Id="rId2" Target="worksheets/data.xml"/></Relationships>"#;
const STRINGS: &str = r#"<sst><si><t>name</t></si><si><r><t>ri</t></r><r><t>ch</t></r><rPh><t>phonetic</t></rPh></si></sst>"#;
const DATA: &str = r#"<worksheet><sheetData>
    <row><c r="A1" t="s"><v>0</v></c><c r="C1" t="inlineStr"><is><t>in|line</t></is></c></row>
    <row><c r="A2"/><c r="B2" t="str"><v></v></c></row>
    <row><c r="B3" t="s"><v>1</v></c><c t="b"><v>1</v></c><c r="D3"><f>1+1</f><v>2.5</v></c></row>
</sheetData></worksheet>"#;
const EMPTY: &str = "<worksheet><sheetData/></worksheet>";

#[test]
fn xlsx_converts_sheets_in_workbook_order() {
    let file = workbook(
        Some(RELS),
        &[
            ("xl/sharedStrings.xml", STRINGS),
            ("xl/worksheets/data.xml", DATA),
            ("xl/worksheets/empty.xml", EMPTY),
        ],
    );
    let converted = convert("a.xlsx", &file).unwrap();
    assert_eq!(converted.format, "xlsx");
    assert_eq!(
        converted.markdown,
        "## A & B\n\n| name |  | in\\|line |  |\n| --- | --- | --- | --- |\n|  | rich | TRUE | 2.5 |\n"
    );
}

#[test]
fn xlsx_without_relationships_uses_numbered_sheets() {
    let one = r#"<worksheet><sheetData><row><c><v>1</v></c></row></sheetData></worksheet>"#;
    let two = r#"<worksheet><sheetData><row><c><v>2</v></c></row></sheetData></worksheet>"#;
    let file = workbook(
        None,
        &[
            ("xl/worksheets/sheet1.xml", one),
            ("xl/worksheets/sheet2.xml", two),
        ],
    );
    assert_eq!(
        markdown_of("a.xlsx", &file),
        "## A & B\n\n| 1 |\n| --- |\n\n## Empty\n\n| 2 |\n| --- |\n"
    );
}

#[test]
fn xlsx_skips_chart_sheets() {
    let rels = r#"<Relationships><Relationship Id="rId1" Type="x/chartsheet" Target="chartsheets/sheet1.xml"/><Relationship Id="rId2" Type="x/worksheet" Target="worksheets/data.xml"/></Relationships>"#;
    let data = r#"<worksheet><sheetData><row><c><v>1</v></c></row></sheetData></worksheet>"#;
    let file = workbook(Some(rels), &[("xl/worksheets/data.xml", data)]);
    assert_eq!(markdown_of("a.xlsx", &file), "## A & B\n\n| 1 |\n| --- |\n");
}

#[test]
fn xlsx_rejects_bad_cells_and_targets() {
    for cell in [
        r#"<c r="XFE1"><v>1</v></c>"#,
        r#"<c r="ZZZZZZZZZZZZZZZZZZZZ1"><v>1</v></c>"#,
        r#"<c r="12"><v>1</v></c>"#,
        r#"<c r="XFD1"><v>1</v></c><c><v>2</v></c>"#,
        r#"<c t="s"><v>99</v></c>"#,
    ] {
        let data = format!("<worksheet><sheetData><row>{cell}</row></sheetData></worksheet>");
        let file = workbook(Some(RELS), &[("xl/worksheets/data.xml", &data)]);
        assert_eq!(error_of("a.xlsx", &file), KnowledgeError::InvalidXml);
    }
    let escape = RELS.replace("worksheets/data.xml", "../../data.xml");
    assert_eq!(
        error_of("a.xlsx", &workbook(Some(&escape), &[])),
        KnowledgeError::InvalidArchive
    );
}

#[test]
fn missing_parts_are_reported() {
    let other = zip(&[("other.xml", "<a/>")]);
    assert_eq!(error_of("a.docx", &other), KnowledgeError::MissingPart);
    assert_eq!(error_of("a.xlsx", &other), KnowledgeError::MissingPart);
    assert_eq!(
        error_of("a.xlsx", &workbook(Some(RELS), &[])),
        KnowledgeError::MissingPart
    );
}

#[test]
fn corrupt_archives_and_xml_are_errors() {
    for filename in ["a.docx", "a.xlsx"] {
        for bytes in [&b""[..], b"not a zip", b"PK\x03\x04"] {
            assert_eq!(error_of(filename, bytes), KnowledgeError::InvalidArchive);
        }
    }
    for xml in [
        "",
        "text",
        "<w:document><w:body>",
        "<w:document></w:body>",
        "<html/>",
        "<document/><document/>",
        "<document>&#0;</document>",
    ] {
        let file = zip(&[("word/document.xml", xml)]);
        assert_eq!(
            error_of("a.docx", &file),
            KnowledgeError::InvalidXml,
            "{xml}"
        );
    }
}

#[test]
fn custom_entities_are_not_expanded() {
    let xml =
        r#"<!DOCTYPE d [<!ENTITY a "expanded">]><document><p><r><t>&a;</t></r></p></document>"#;
    let file = zip(&[("word/document.xml", xml)]);
    assert_eq!(markdown_of("a.docx", &file), "&a;");
}

#[test]
fn oversized_entries_are_rejected_whatever_size_they_declare() {
    let size = 20 * MIB + 1;
    let mut file = zip(&[("word/document.xml", &" ".repeat(size))]);
    assert_eq!(error_of("a.docx", &file), KnowledgeError::TooLarge);

    // Forge the uncompressed size in both headers.
    let declared = u32::try_from(size).unwrap().to_le_bytes();
    let offsets: Vec<usize> = (0..file.len() - 3)
        .filter(|&at| file[at..at + 4] == declared)
        .collect();
    assert_eq!(offsets.len(), 2);
    for at in offsets {
        file[at..at + 4].copy_from_slice(&10_u32.to_le_bytes());
    }
    assert!(matches!(
        error_of("a.docx", &file),
        KnowledgeError::TooLarge | KnowledgeError::InvalidArchive
    ));
}

#[test]
fn repeated_sheets_and_strings_are_bounded() {
    let sheets = r#"<sheet name="s" r:id="rId2"/>"#.repeat(20);
    let book = format!(r#"<workbook xmlns:r="r"><sheets>{sheets}</sheets></workbook>"#);
    let big_empty = format!("<worksheet>{}</worksheet>", " ".repeat(10 * MIB));
    let file = zip(&[
        ("xl/workbook.xml", &book),
        ("xl/_rels/workbook.xml.rels", RELS),
        ("xl/worksheets/data.xml", &big_empty),
    ]);
    assert_eq!(error_of("a.xlsx", &file), KnowledgeError::TooLarge);

    let strings = format!("<sst><si><t>{}</t></si></sst>", "x".repeat(MIB));
    let row = r#"<row><c t="s"><v>0</v></c></row>"#.repeat(30);
    let data = format!("<worksheet><sheetData>{row}</sheetData></worksheet>");
    let file = workbook(
        Some(RELS),
        &[
            ("xl/sharedStrings.xml", &strings),
            ("xl/worksheets/data.xml", &data),
        ],
    );
    assert_eq!(error_of("a.xlsx", &file), KnowledgeError::TooLarge);
}

#[test]
fn damaged_office_files_never_panic() {
    let files = [
        (
            "a.docx",
            docx("<w:p><w:r><w:t>hi &amp; bye</w:t></w:r></w:p>"),
        ),
        (
            "a.xlsx",
            workbook(
                Some(RELS),
                &[
                    ("xl/sharedStrings.xml", STRINGS),
                    ("xl/worksheets/data.xml", DATA),
                    ("xl/worksheets/empty.xml", EMPTY),
                ],
            ),
        ),
    ];
    for (filename, file) in files {
        for end in 0..file.len() {
            assert!(convert(filename, &file[..end]).is_err());
        }
        for at in 0..file.len() {
            let mut damaged = file.clone();
            damaged[at] ^= 0xff;
            // Some bytes do not matter; only a panic is a failure.
            let _ = convert(filename, &damaged);
        }
    }
}
