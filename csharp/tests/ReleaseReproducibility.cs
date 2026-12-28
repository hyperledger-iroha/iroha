#:property PublishAot=false
// Run from csharp after restore. Build only the managed library, never a second package.
using System.Diagnostics;
using System.Reflection.Metadata;
using System.Reflection.PortableExecutable;
using System.Security.Cryptography;
using System.Text.Json;

const string sdk = "Hyperledger.Iroha.Sdk";
const string project = "src/" + sdk;
const string prefix = "/_/csharp/" + project + "/";
using var assets = JsonDocument.Parse(File.ReadAllBytes($"{project}/obj/project.assets.json"));
string feed = assets.RootElement.GetProperty("project").GetProperty("restore")
    .GetProperty("packagesPath").GetString()!;
if (!Path.IsPathFullyQualified(feed) || !Directory.Exists(feed))
    throw new InvalidDataException("Restore the SDK before comparing Release outputs.");

string Build(string root)
{
    // Exclude all previous build products. Each root gets its own restore, compiler and outputs.
    foreach (string file in Directory.EnumerateFiles(project, "*", SearchOption.AllDirectories)
        .Where(file => Path.GetRelativePath(project, file).Split(Path.DirectorySeparatorChar)[0] is not ("bin" or "obj"))
        .Concat(["global.json", "Directory.Build.props", "Directory.Packages.props", "README.md"]))
    {
        string target = Path.Combine(root, file);
        Directory.CreateDirectory(Path.GetDirectoryName(target)!);
        File.Copy(file, target);
    }

    void Dotnet(params string[] arguments)
    {
        var start = new ProcessStartInfo("dotnet") { WorkingDirectory = root, UseShellExecute = false };
        foreach (string argument in arguments)
            start.ArgumentList.Add(argument);
        start.Environment["DOTNET_CLI_HOME"] = Path.Combine(root, "home");
        start.Environment["NUGET_PACKAGES"] = Path.Combine(root, "packages");
        start.Environment["NUGET_HTTP_CACHE_PATH"] = Path.Combine(root, "http");
        start.Environment.Remove("PathMap");
        using var process = Process.Start(start) ?? throw new InvalidOperationException("Cannot start dotnet.");
        process.WaitForExit();
        if (process.ExitCode != 0)
            throw new InvalidOperationException($"dotnet {arguments[0]} failed with exit {process.ExitCode}.");
    }

    Dotnet("restore", project, "--source", feed, "--disable-build-servers");
    Dotnet("build", project, "-c", "Release", "--no-restore", "-warnaserror",
        "--disable-build-servers", "-p:UseSharedCompilation=false", "-m:1");
    return Path.Combine(root, project, "bin", "Release", "net10.0", sdk);
}

void CheckPath(string path)
{
    if (!path.Replace('\\', '/').StartsWith(prefix, StringComparison.Ordinal))
        throw new InvalidDataException($"Unmapped SDK debug path: {path}");
}

var scratch = Directory.CreateTempSubdirectory("iroha-sdk-");
try
{
    string left = Build(Path.Combine(scratch.FullName, "a"));
    string right = Build(Path.Combine(scratch.FullName, "different-root"));
    foreach (string extension in new[] { ".dll", ".pdb", ".xml", ".deps.json" })
    {
        byte[] bytes = File.ReadAllBytes(left + extension);
        if (bytes.Length == 0 || !bytes.AsSpan().SequenceEqual(File.ReadAllBytes(right + extension)))
            throw new InvalidDataException($"Release output differs between roots: {sdk}{extension}");
        Console.WriteLine($"{Convert.ToHexString(SHA256.HashData(bytes))}  {sdk}{extension}");
    }

    using var pe = new PEReader(File.OpenRead(left + ".dll"));
    var codeView = pe.ReadDebugDirectory().Single(entry => entry.Type == DebugDirectoryEntryType.CodeView);
    CheckPath(pe.ReadCodeViewDebugDirectoryData(codeView).Path);
    using var pdb = MetadataReaderProvider.FromPortablePdbStream(File.OpenRead(left + ".pdb"));
    var reader = pdb.GetMetadataReader();
    if (reader.Documents.Count == 0)
        throw new InvalidDataException("Empty SDK portable PDB.");
    foreach (var handle in reader.Documents)
        CheckPath(reader.GetString(reader.GetDocument(handle).Name));
}
finally
{
    scratch.Delete(recursive: true);
}
