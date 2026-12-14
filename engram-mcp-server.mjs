#!/usr/bin/env node
/**
 * EngramGraph — Standalone Model Context Protocol (MCP) Server
 * Enables Claude Code CLI, Cursor, Windsurf, Claude Desktop, and OpenAI Codex
 * to interact directly with the EngramGraph persistent multi-agent memory engine.
 *
 * Usage:
 *   node engram-mcp-server.mjs
 * Or with Claude CLI:
 *   claude mcp add engram-memory -- node ./engram-mcp-server.mjs
 */

import readline from 'readline';

const ENGRAM_ENDPOINT = process.env.ENGRAM_URL || 'http://localhost:3000';
const CLIENT_NAME = process.env.ENGRAM_CLIENT || 'Engram MCP Client';
const API_TOKEN = process.env.ENGRAM_API_TOKEN || '';

const rl = readline.createInterface({
  input: process.stdin,
  output: process.stdout,
  terminal: false,
});

rl.on('line', async (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  try {
    const request = JSON.parse(trimmed);
    const res = await fetch(`${ENGRAM_ENDPOINT}/api/mcp`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        'X-Engram-Client': CLIENT_NAME,
        ...(API_TOKEN ? { Authorization: `Bearer ${API_TOKEN}` } : {}),
      },
      body: JSON.stringify(request),
    });
    const data = await res.json();
    process.stdout.write(JSON.stringify(data) + '\n');
  } catch (err) {
    process.stdout.write(
      JSON.stringify({
        jsonrpc: '2.0',
        id: null,
        error: { code: -32603, message: err?.message || 'MCP execution error' },
      }) + '\n'
    );
  }
});
