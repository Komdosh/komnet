import { McpServer, ResourceTemplate } from '@modelcontextprotocol/server';
import * as z from 'zod';
import { openBackend } from '@komnet/daemon';
export { openBackend };

// Host SDK callbacks may use any backend implementing the public interface.
// Rust owns validation, dispatch and response formatting on both surfaces.
export function createMcpServer(backend, project) {
  function next(method, params, completed) {
    const request = { jsonrpc: '2.0', id: 1, method, params };
    return native.mcpNext(JSON.stringify({ project, mode: backend.mode, request, completed }));
  }
  function metadata(method) { return next(method, {}, []).response.result; }
  async function handle(method, params) {
    const completed = [];
    for (;;) {
      const { call, response } = next(method, params, completed);
      if (response) {
        if (response.error) throw Object.assign(new Error(response.error.message), response.error);
        return response.result;
      }
      try {
        const value = call.method === 'networks'
          ? await backend.networks()
          : await backend.call(call.method, call.params, call.network ?? undefined);
        completed.push({ value });
      } catch (error) {
        completed.push({ error: String(error?.message ?? error) });
      }
    }
  }
  const { serverInfo, instructions } = metadata('initialize');
  const server = new McpServer(serverInfo, { instructions });
  for (const { name, inputSchema, ...info } of metadata('tools/list').tools) {
    server.registerTool(name, { ...info, inputSchema: z.fromJSONSchema(inputSchema) },
      args => handle('tools/call', { name, arguments: args }));
  }
  const read = uri => handle('resources/read', { uri: String(uri) });
  for (const { name, uri, ...info } of metadata('resources/list').resources)
    server.registerResource(name, uri, info, read);
  for (const { name, uriTemplate, ...info } of metadata('resources/templates/list').resourceTemplates)
    server.registerResource(name, new ResourceTemplate(uriTemplate, { list: undefined }), info, read);
  return server;
}
export async function runStdioServer(options = {}) {
  await native.mcpStdio(JSON.stringify(options));
}
