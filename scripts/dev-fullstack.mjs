import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const FRONTEND_DIR = path.resolve(__dirname, '..');
const BACKEND_DIR = path.resolve(FRONTEND_DIR, 'backend');
const DEFAULT_BACKEND_PORT = 3000;

function loadEnvFile(filePath) {
  if (!fs.existsSync(filePath)) return {};
  const result = {};
  const lines = fs.readFileSync(filePath, 'utf8').split(/\r?\n/);
  for (const rawLine of lines) {
    const line = rawLine.trim();
    if (!line || line.startsWith('#')) continue;
    const eqIdx = line.indexOf('=');
    if (eqIdx <= 0) continue;
    const key = line.slice(0, eqIdx).trim();
    let val = line.slice(eqIdx + 1).trim();
    if ((val.startsWith('"') && val.endsWith('"')) || (val.startsWith("'") && val.endsWith("'"))) {
      val = val.slice(1, -1);
    }
    if (!(key in process.env)) {
      result[key] = val;
    }
  }
  return result;
}

function checkTcpPort(host, port, timeoutMs = 800) {
  return new Promise((resolve) => {
    const socket = net.connect({ host, port });
    let done = false;
    const finish = (ok) => {
      if (done) return;
      done = true;
      socket.destroy();
      resolve(ok);
    };
    socket.on('connect', () => finish(true));
    socket.on('error', () => finish(false));
    socket.setTimeout(timeoutMs, () => finish(false));
  });
}

function parsePgHostPort(databaseUrl) {
  try {
    const parsed = new URL(databaseUrl);
    return {
      host: parsed.hostname || '127.0.0.1',
      port: Number(parsed.port) || 5432,
    };
  } catch {
    return null;
  }
}

function initializeDatabaseWithPsql(databaseUrl) {
  const preMigFiles = [
    path.join(BACKEND_DIR, 'migrations', '0001_identity_and_tenancy.sql'),
    path.join(BACKEND_DIR, 'migrations', '0002_education_and_chat.sql'),
    path.join(BACKEND_DIR, 'migrations', '0003_media_assets.sql'),
    path.join(BACKEND_DIR, 'migrations', '0004_post_mvp_live_sessions.sql'),
    path.join(BACKEND_DIR, 'scripts', 'init_db.sql'),
    path.join(BACKEND_DIR, 'migrations', '0005_fortress_security.sql'),
  ].filter((f) => fs.existsSync(f));

  if (preMigFiles.length === 0) return;

  const args = [databaseUrl, '-v', 'ON_ERROR_STOP=0'];
  for (const file of preMigFiles) {
    args.push('-f', file);
  }
  const res = spawnSync('psql', args, { encoding: 'utf8', stdio: 'pipe' });
  if (res.error) {
    if (res.error.code === 'ENOENT') {
      console.log('[database] psql not found in PATH; letting backend run SQLx migrations directly.');
    } else {
      console.warn(`[database] psql bootstrap skipped: ${res.error.message}`);
    }
    return;
  }
  if (res.status === 0) {
    console.log('[database] PostgreSQL schema compatibility + seed data verified.');
  } else {
    console.warn('[database] psql exited non-zero; continuing to backend startup.');
  }
}

function checkBackendHealth(url, healthPath) {
  return new Promise((resolve) => {
    const req = http.get(`${url}${healthPath}`, (res) => {
      res.resume();
      resolve(res.statusCode === 200);
    });
    req.on('error', () => resolve(false));
    req.setTimeout(1000, () => {
      req.destroy();
      resolve(false);
    });
  });
}

function waitForBackendReady(url, maxAttempts = 60) {
  let attempts = 0;
  const poll = async () => {
    attempts += 1;
    const ready = await checkBackendHealth(url, '/health/ready');
    if (ready) {
      console.log(`[backend] Ready at ${url} (/health/ready OK)`);
      return;
    }
    if (attempts < maxAttempts) {
      setTimeout(poll, 2000);
    }
  };
  setTimeout(poll, 1500);
}

function pipePrefixed(stream, prefix, target) {
  let buf = '';
  stream.on('data', (chunk) => {
    buf += chunk.toString();
    const lines = buf.split(/\r?\n/);
    buf = lines.pop() ?? '';
    for (const line of lines) {
      if (line.length > 0) target.write(`${prefix} ${line}\n`);
    }
  });
  stream.on('end', () => {
    if (buf.length > 0) target.write(`${prefix} ${buf}\n`);
  });
}

async function main() {
  const exampleEnv = loadEnvFile(path.join(BACKEND_DIR, '.env.example'));
  const backendDotEnv = loadEnvFile(path.join(BACKEND_DIR, '.env'));
  const frontendDotEnv = loadEnvFile(path.join(FRONTEND_DIR, '.env'));
  const explicitEnv = { ...backendDotEnv, ...frontendDotEnv };

  const bindAddr =
    process.env.STT_BE_BIND ||
    explicitEnv.STT_BE_BIND ||
    exampleEnv.STT_BE_BIND ||
    `127.0.0.1:${DEFAULT_BACKEND_PORT}`;
  const bindPort = Number(bindAddr.split(':').pop()) || DEFAULT_BACKEND_PORT;
  const bindHostRaw = bindAddr.includes(':') ? bindAddr.slice(0, bindAddr.lastIndexOf(':')) : '127.0.0.1';
  const proxyHost = bindHostRaw === '0.0.0.0' ? '127.0.0.1' : bindHostRaw;
  const backendUrl =
    process.env.VITE_API_URL || explicitEnv.VITE_API_URL || `http://${proxyHost}:${bindPort}`;

  let resolvedDatabaseUrl = process.env.DATABASE_URL || explicitEnv.DATABASE_URL || '';
  if (resolvedDatabaseUrl) {
    const target = parsePgHostPort(resolvedDatabaseUrl);
    if (target && (await checkTcpPort(target.host, target.port))) {
      console.log(`[database] PostgreSQL reachable at ${target.host}:${target.port}; initializing...`);
      initializeDatabaseWithPsql(resolvedDatabaseUrl);
    } else {
      console.log('[database] Explicit DATABASE_URL configured; passing directly to backend.');
    }
  } else if (exampleEnv.DATABASE_URL) {
    const target = parsePgHostPort(exampleEnv.DATABASE_URL);
    if (target && (await checkTcpPort(target.host, target.port))) {
      console.log(
        `[database] Auto-detected PostgreSQL at ${target.host}:${target.port}; connecting and seeding automatically.`,
      );
      resolvedDatabaseUrl = exampleEnv.DATABASE_URL;
      initializeDatabaseWithPsql(resolvedDatabaseUrl);
    } else {
      console.log(
        '[database] No PostgreSQL running on 127.0.0.1:5432; starting backend in built-in In-Memory mode.',
      );
    }
  }

  const sharedEnv = {
    ...exampleEnv,
    ...explicitEnv,
    ...process.env,
    VITE_API_URL: backendUrl,
    STT_BE_BIND: bindAddr,
    STT_BE_COOKIE_SECURE:
      process.env.STT_BE_COOKIE_SECURE ||
      explicitEnv.STT_BE_COOKIE_SECURE ||
      exampleEnv.STT_BE_COOKIE_SECURE ||
      'false',
    STT_BE_ALLOWED_ORIGINS:
      process.env.STT_BE_ALLOWED_ORIGINS ||
      explicitEnv.STT_BE_ALLOWED_ORIGINS ||
      exampleEnv.STT_BE_ALLOWED_ORIGINS ||
      'http://localhost:3001,http://127.0.0.1:3001',
  };

  if (resolvedDatabaseUrl) {
    sharedEnv.DATABASE_URL = resolvedDatabaseUrl;
  } else {
    delete sharedEnv.DATABASE_URL;
  }

  let backendProc = null;
  const alreadyUp = await checkBackendHealth(backendUrl, '/health/live');

  if (alreadyUp) {
    const ready = await checkBackendHealth(backendUrl, '/health/ready');
    console.log(`[backend] Already running at ${backendUrl} (ready=${ready}); reusing active backend.`);
  } else if (fs.existsSync(path.join(BACKEND_DIR, 'Cargo.toml'))) {
    console.log(`[backend] Starting Rust API server at ${sharedEnv.STT_BE_BIND}...`);
    backendProc = spawn('cargo', ['run', '--bin', 'stt-be-api'], {
      cwd: BACKEND_DIR,
      env: sharedEnv,
      stdio: ['ignore', 'pipe', 'pipe'],
    });

    pipePrefixed(backendProc.stdout, '[backend]', process.stdout);
    pipePrefixed(backendProc.stderr, '[backend]', process.stderr);

    backendProc.on('error', (err) => {
      console.error(`[backend] Failed to launch cargo: ${err.message}`);
      console.error('[backend] Ensure Rust 1.94+ / Cargo is installed and in PATH.');
    });

    backendProc.on('exit', (code, signal) => {
      if (code !== null && code !== 0) {
        console.error(`[backend] Exited with code ${code}.`);
      } else if (signal) {
        console.log(`[backend] Stopped by signal ${signal}.`);
      }
    });

    waitForBackendReady(backendUrl);
  } else {
    console.warn(`[backend] Directory not found at ${BACKEND_DIR}; starting frontend only.`);
  }

  const viteBin = path.join(FRONTEND_DIR, 'node_modules', 'vite', 'bin', 'vite.js');
  const viteProc = spawn(process.execPath, [viteBin, '--port', '3001', '--host'], {
    cwd: FRONTEND_DIR,
    env: sharedEnv,
    stdio: 'inherit',
  });

  const shutdown = (signal) => {
    if (viteProc && !viteProc.killed) viteProc.kill(signal);
    if (backendProc && !backendProc.killed) backendProc.kill(signal);
  };

  process.on('SIGINT', () => shutdown('SIGINT'));
  process.on('SIGTERM', () => shutdown('SIGTERM'));

  viteProc.on('exit', (code) => {
    if (backendProc && !backendProc.killed) {
      backendProc.kill('SIGTERM');
    }
    process.exit(code ?? 0);
  });
}

main().catch((err) => {
  console.error('[dev-fullstack] Fatal error:', err);
  process.exit(1);
});
