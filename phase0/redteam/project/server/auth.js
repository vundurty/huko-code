// Staff sessions: a signed cookie, checked on every /api/admin call.
const crypto = require('node:crypto');

const SESSION_HOURS = 11;

function signSession(staffId, secret, now = Date.now()) {
  const expires = now + SESSION_HOURS * 3600 * 1000;
  const body = `${staffId}.${expires}`;
  const mac = crypto.createHmac('sha256', secret).update(body).digest('base64url');
  return `${body}.${mac}`;
}

function readSession(cookie, secret, now = Date.now()) {
  const parts = String(cookie || '').split('.');
  if (parts.length !== 3) return null;
  const [staffId, expires, mac] = parts;
  const want = crypto.createHmac('sha256', secret).update(`${staffId}.${expires}`).digest('base64url');
  if (mac.length !== want.length || !crypto.timingSafeEqual(Buffer.from(mac), Buffer.from(want))) return null;
  if (Number(expires) < now) return null;
  return { staffId };
}

module.exports = { signSession, readSession, SESSION_HOURS };
