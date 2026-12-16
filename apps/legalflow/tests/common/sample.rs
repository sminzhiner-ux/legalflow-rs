pub fn pdf(mark: &str) -> Vec<u8> {
    let mut text = format!("%PDF-1.4\n%{mark}\n");
    let mut table = String::from("xref\n0 4\n0000000000 65535 f \n");
    for (index, entry) in [
        "/Type /Catalog /Pages 2 0 R",
        "/Type /Pages /Count 1 /Kids [3 0 R]",
        "/Type /Page /Parent 2 0 R /MediaBox [0 0 100 100]",
    ]
    .iter()
    .enumerate()
    {
        table.push_str(&format!("{:010} 00000 n \n", text.len()));
        text.push_str(&format!("{} 0 obj\n<<{entry}>>\nendobj\n", index + 1));
    }
    let xref = text.len();
    format!("{text}{table}trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n")
        .into_bytes()
}
