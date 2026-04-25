import * as path from "path";
import { workspace, ExtensionContext, window } from "vscode";
import {
  LanguageClient,
  LanguageClientOptions,
  ServerOptions,
  TransportKind,
} from "vscode-languageclient/node";

let client: LanguageClient | undefined;

export async function activate(context: ExtensionContext): Promise<void> {
  const config = workspace.getConfiguration("sv-lsp");
  const configured = config.get<string>("serverPath")?.trim();
  const serverCommand =
    configured && configured.length > 0
      ? configured
      : resolveBundledServer(context) ?? "sv-lsp";

  const serverOptions: ServerOptions = {
    run: { command: serverCommand, transport: TransportKind.stdio },
    debug: { command: serverCommand, transport: TransportKind.stdio },
  };

  const clientOptions: LanguageClientOptions = {
    documentSelector: [
      { scheme: "file", language: "systemverilog" },
      { scheme: "file", language: "verilog" },
    ],
    synchronize: {
      fileEvents: workspace.createFileSystemWatcher(
        "**/*.{sv,svh,v,vh,f}"
      ),
    },
  };

  client = new LanguageClient(
    "sv-lsp",
    "sv-lsp",
    serverOptions,
    clientOptions
  );

  try {
    await client.start();
  } catch (err) {
    window.showErrorMessage(
      `sv-lsp failed to start. Tried '${serverCommand}'. ${String(err)}`
    );
  }
}

export async function deactivate(): Promise<void> {
  await client?.stop();
}

function resolveBundledServer(ctx: ExtensionContext): string | undefined {
  const exe = process.platform === "win32" ? "sv-lsp.exe" : "sv-lsp";
  const candidate = path.join(ctx.extensionPath, "server", exe);
  return candidate;
}
