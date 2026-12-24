// What the schemas of Office call wrong in .docx, .xlsx and .pptx files, a JSON line each:
// {"file": ..., "errors": ["part: what", ...]} or {"file": ..., "refused": "..."}.
// Run by scripts/office-readers.py.
using System.Text.Json;
using DocumentFormat.OpenXml;
using DocumentFormat.OpenXml.Packaging;
using DocumentFormat.OpenXml.Validation;

foreach (var file in args)
{
    var found = new Dictionary<string, object> { ["file"] = file };
    try
    {
        var how = new OpenSettings { AutoSave = false };
        using OpenXmlPackage doc = Path.GetExtension(file).ToLowerInvariant() switch
        {
            ".docx" => WordprocessingDocument.Open(file, false, how),
            ".xlsx" => SpreadsheetDocument.Open(file, false, how),
            _ => PresentationDocument.Open(file, false, how),
        };
        var check = new OpenXmlValidator(FileFormatVersions.Microsoft365) { MaxNumberOfErrors = 400 };
        found["errors"] = check.Validate(doc).Select(e => $"{e.Part?.Uri}: {e.Path?.XPath}: {e.Description}").ToList();
    }
    catch (Exception e)
    {
        found["refused"] = $"{e.GetType().Name}: {e.Message}";
    }
    Console.WriteLine(JsonSerializer.Serialize(found));
}
