// The sandbox scripts see. Plain JavaScript, evaluated once per script run.
// Host functions: __hash, __b64, __unb64, __dynamic, __send. State: __state (JSON).
(() => {
  const S = JSON.parse(__state);
  const str = (v) => (typeof v === "string" ? v : v === undefined ? "undefined" : JSON.stringify(v));

  // ---- text <-> hex -------------------------------------------------------
  const utf8Hex = (s) =>
    encodeURIComponent(s).replace(/%([0-9A-F]{2})|(.)/g, (_, h, c) =>
      h ? h.toLowerCase() : c.charCodeAt(0).toString(16).padStart(2, "0"));
  const hexUtf8 = (h) => {
    try { return decodeURIComponent(h.replace(/../g, "%$&")); } catch { throw new Error("Malformed UTF-8 data"); }
  };
  const latinHex = (s) => Array.from(s, (c) => (c.charCodeAt(0) & 255).toString(16).padStart(2, "0")).join("");
  const hexLatin = (h) => h.replace(/../g, (x) => String.fromCharCode(parseInt(x, 16)));

  // ---- console ------------------------------------------------------------
  globalThis.console = {};
  for (const level of ["log", "info", "warn", "error", "debug"]) {
    console[level] = (...a) => {
      S.console.push({ level: level === "debug" ? "log" : level, text: a.map((v) => (v instanceof Error ? String(v) : str(v))).join(" ") });
    };
  }

  // ---- timers: run in order after the script, without real waiting ---------
  let timers = [], seq = 0;
  globalThis.setTimeout = (fn, ms = 0) => { timers.push({ id: ++seq, at: +ms || 0, fn }); return seq; };
  globalThis.clearTimeout = (id) => { timers = timers.filter((t) => t.id !== id); };
  globalThis.setInterval = globalThis.setTimeout;
  globalThis.clearInterval = globalThis.clearTimeout;
  globalThis.__tick = () => {
    if (!timers.length) return false;
    timers.sort((a, b) => a.at - b.at || a.id - b.id);
    timers.shift().fn();
    return true;
  };

  // ---- variables ------------------------------------------------------------
  const replaceIn = (text) => String(text).replace(/\{\{\s*([^{}]+?)\s*\}\}/g, (m, k) => {
    const v = lookup(k) ?? __dynamic(k);
    return v === undefined || v === null ? m : v;
  });
  const lookup = (k) => {
    for (const m of [S.local, S.data, S.env, S.collection, S.globals]) if (Object.hasOwn(m, k)) return m[k];
    return undefined;
  };
  const store = (m) => ({
    get: (k) => m[k],
    set: (k, v) => { m[k] = str(v); },
    unset: (k) => { delete m[k]; },
    has: (k) => Object.hasOwn(m, k),
    clear: () => { for (const k of Object.keys(m)) delete m[k]; },
    toObject: () => ({ ...m }),
    replaceIn,
  });

  // ---- headers and requests ---------------------------------------------------
  const headerList = (rows) => {
    const at = (k) => rows.findIndex((r) => r[0].toLowerCase() === String(k).toLowerCase());
    const pair = (h, v) => (typeof h === "string" ? [h, str(v)] : [h.key, str(h.value)]);
    return {
      get: (k) => (at(k) < 0 ? undefined : rows[at(k)][1]),
      has: (k) => at(k) >= 0,
      add: (h, v) => { rows.push(pair(h, v)); },
      upsert: (h, v) => { const p = pair(h, v), i = at(p[0]); if (i < 0) rows.push(p); else rows[i][1] = p[1]; },
      remove: (k) => { const i = at(k); if (i >= 0) rows.splice(i, 1); },
      each: (f) => rows.forEach(([key, value]) => f({ key, value })),
      all: () => rows.map(([key, value]) => ({ key, value })),
      toObject: () => Object.fromEntries(rows),
    };
  };
  const urlObject = (get, set) => ({
    toString: get,
    getHost: () => get().replace(/^[a-z]+:\/\//i, "").split(/[/?#:]/)[0],
    getPath: () => "/" + get().replace(/^[a-z]+:\/\//i, "").split(/[?#]/)[0].split("/").slice(1).join("/"),
    getQueryString: () => (get().split("?")[1] || "").split("#")[0],
    getPathWithQuery() { const q = this.getQueryString(); return this.getPath() + (q ? "?" + q : ""); },
    update: set,
  });
  const responseObject = (r) => ({
    code: r.code,
    status: r.status,
    responseTime: r.time,
    responseSize: r.size,
    headers: headerList(r.headers),
    text: () => r.body,
    json: () => { try { return JSON.parse(r.body); } catch (e) { throw new Error("The response is not valid JSON"); } },
    reason: () => r.status,
    to: undefined,
  });

  // ---- expect: the part of chai that API tests use -------------------------------
  const eql = (a, b) => {
    if (Object.is(a, b)) return true;
    if (typeof a !== "object" || typeof b !== "object" || !a || !b || Array.isArray(a) !== Array.isArray(b)) return false;
    const k = Object.keys(a);
    return k.length === Object.keys(b).length && k.every((x) => Object.hasOwn(b, x) && eql(a[x], b[x]));
  };
  const typeOf = (v) => (v === null ? "null" : Array.isArray(v) ? "array" : typeof v);
  const show = (v) => (typeof v === "string" ? `'${v}'` : typeof v === "function" ? "function" : str(v));

  class Assertion {
    constructor(v, not = false, deep = false) { this._v = v; this._n = not; this._d = deep; }
    _check(ok, what) {
      if (!!ok === this._n) throw new Error(`expected ${show(this._show ?? this._v)} ${this._n ? "not " : ""}to ${what}`);
      return this;
    }
    get not() { const a = new Assertion(this._v, !this._n, this._d); a._show = this._show; return a; }
    get deep() { const a = new Assertion(this._v, this._n, true); a._show = this._show; return a; }
    get ok() { return this._check(this._v, "be truthy"); }
    get true() { return this._check(this._v === true, "be true"); }
    get false() { return this._check(this._v === false, "be false"); }
    get null() { return this._check(this._v === null, "be null"); }
    get undefined() { return this._check(this._v === undefined, "be undefined"); }
    get exist() { return this._check(this._v !== null && this._v !== undefined, "exist"); }
    get NaN() { return this._check(Number.isNaN(this._v), "be NaN"); }
    get empty() {
      const v = this._v;
      return this._check(v && typeof v === "object" ? Object.keys(v).length === 0 : v === "", "be empty");
    }
    equal(x) { return this._check(this._d ? eql(this._v, x) : this._v === x, `equal ${show(x)}`); }
    eql(x) { return this._check(eql(this._v, x), `deeply equal ${show(x)}`); }
    above(n) { return this._check(this._v > n, `be above ${n}`); }
    below(n) { return this._check(this._v < n, `be below ${n}`); }
    least(n) { return this._check(this._v >= n, `be at least ${n}`); }
    most(n) { return this._check(this._v <= n, `be at most ${n}`); }
    within(a, b) { return this._check(this._v >= a && this._v <= b, `be within ${a}..${b}`); }
    closeTo(n, d) { return this._check(Math.abs(this._v - n) <= d, `be close to ${n} +/- ${d}`); }
    oneOf(l) { return this._check(l.some((x) => eql(x, this._v)), `be one of ${show(l)}`); }
    match(r) { return this._check(r.test(this._v), `match ${r}`); }
    string(s) { return this._check(String(this._v).includes(s), `contain ${show(s)}`); }
    lengthOf(n) { return this._check(this._v != null && this._v.length === n, `have length ${n}`); }
    instanceOf(c) { return this._check(this._v instanceof c, `be an instance of ${c.name}`); }
    satisfy(f) { return this._check(f(this._v), "satisfy the function"); }
    keys(...k) {
      const want = k.flat(), have = Object.keys(this._v ?? {});
      return this._check(want.every((x) => have.includes(x)) && (this._some || want.length === have.length), `have keys ${show(want)}`);
    }
    property(k, v) {
      const o = this._v;
      const has = o !== null && o !== undefined && k in Object(o);
      if (arguments.length > 1) return this._check(has && eql(o[k], v), `have property '${k}' of ${show(v)}`);
      this._check(has, `have property '${k}'`);
      return this._n ? this : new Assertion(o[k]);
    }
    throw() { let t = false; try { this._v(); } catch { t = true; } return this._check(t, "throw"); }
    // Response shorthands: pm.response.to.have.status(200)
    status(s) {
      return typeof s === "number"
        ? this._check(this._v.code === s, `have status code ${s} but got ${this._v.code}`)
        : this._check(this._v.status === s, `have status '${s}' but got '${this._v.status}'`);
    }
    header(k, v) {
      const got = this._v.headers.get(k);
      return this._check(got !== undefined && (v === undefined || got === v), v === undefined ? `have header '${k}'` : `have header '${k}' of ${show(v)}`);
    }
    body(b) {
      const t = this._v.text();
      return this._check(b === undefined ? t.length > 0 : b instanceof RegExp ? b.test(t) : t === (typeof b === "string" ? b : JSON.stringify(b)), "have the given body");
    }
    jsonBody(p, v) {
      let j; try { j = this._v.json(); } catch { return this._check(false, "have a JSON body"); }
      if (p === undefined) return this._check(true, "have a JSON body");
      if (typeof p === "object") return this._check(eql(j, p), `have JSON body ${show(p)}`);
      const got = p.split(/[.[\]]+/).filter(Boolean).reduce((o, k) => (o == null ? undefined : o[k]), j);
      return this._check(v === undefined ? got !== undefined : eql(got, v), `have JSON path '${p}'`);
    }
    get json() { return this.jsonBody(); }
    get success() { const c = this._v.code; return this._check(c >= 200 && c < 300, "be a success response"); }
    get error() { return this._check(this._v.code >= 400, "be an error response"); }
    get clientError() { const c = this._v.code; return this._check(c >= 400 && c < 500, "be a client error"); }
    get serverError() { return this._check(this._v.code >= 500, "be a server error"); }
    get notFound() { return this._check(this._v.code === 404, "be not found"); }
    get unauthorized() { return this._check(this._v.code === 401, "be unauthorized"); }
    get any() { this._some = true; return this; }
    get all() { return this; }
  }
  const P = Assertion.prototype;
  for (const w of ["to", "be", "been", "is", "that", "which", "and", "has", "have", "with", "at", "of", "same", "but", "does", "still"])
    Object.defineProperty(P, w, { get() { return this; } });
  Object.assign(P, { equals: P.equal, eq: P.equal, eqls: P.eql, greaterThan: P.above, gt: P.above, lessThan: P.below, lt: P.below, gte: P.least, lte: P.most, length: P.lengthOf, instanceof: P.instanceOf, key: P.keys });
  // `a('string')` and `include(x)` are also chain words: `to.be.an.object`, `to.include.keys(...)`.
  const callable = (name, fn) => Object.defineProperty(P, name, {
    get() {
      const self = this;
      const f = (...a) => fn.apply(self, a);
      return new Proxy(f, { get: (_, k) => { if (name.startsWith("i") || name.startsWith("c")) self._some = true; const v = self[k]; return typeof v === "function" ? v.bind(self) : v; } });
    },
  });
  const isA = function (t) { return this._check(typeOf(this._v) === String(t).toLowerCase(), `be a ${t}`); };
  const includes = function (x) {
    const v = this._v;
    const ok = typeof v === "string" ? v.includes(x)
      : Array.isArray(v) ? v.some((y) => (this._d ? eql(y, x) : y === x))
      : v && typeof v === "object" ? Object.keys(x).every((k) => eql(v[k], x[k])) : false;
    return this._check(ok, `include ${show(x)}`);
  };
  callable("a", isA); callable("an", isA);
  for (const n of ["include", "includes", "contain", "contains"]) callable(n, includes);

  // ---- pm -----------------------------------------------------------------------
  const test = (name, fn) => {
    const done = (passed, message = "") => S.tests.push({ name: String(name), passed, message });
    try {
      const r = fn((e) => (e ? done(false, String(e.message ?? e)) : done(true)));
      if (r && typeof r.then === "function") r.then(() => done(true), (e) => done(false, String(e?.message ?? e)));
      else if (fn.length === 0) done(true);
    } catch (e) { done(false, String(e?.message ?? e)); }
  };
  test.skip = () => {};

  const sendRequest = (spec, cb) => {
    if (typeof spec === "string") spec = { url: spec };
    let headers = spec.header ?? spec.headers ?? [];
    if (Array.isArray(headers)) headers = headers.map((h) => [h.key, str(h.value)]);
    else if (typeof headers === "string") headers = [headers.split(/:\s*/, 2)];
    else headers = Object.entries(headers).map(([k, v]) => [k, str(v)]);
    let body = spec.body ?? null;
    const set = (ct) => { if (!headers.some((h) => h[0].toLowerCase() === "content-type")) headers.push(["Content-Type", ct]); };
    if (body && typeof body === "object") {
      if (body.mode === "urlencoded") {
        body = (Array.isArray(body.urlencoded) ? body.urlencoded : []).map((p) => `${encodeURIComponent(p.key)}=${encodeURIComponent(p.value)}`).join("&");
        set("application/x-www-form-urlencoded");
      } else { body = body.mode === "raw" ? str(body.raw) : JSON.stringify(body); set("application/json"); }
    }
    const raw = JSON.parse(__send(JSON.stringify({ method: spec.method ?? "GET", url: replaceIn(spec.url?.toString() ?? ""), headers, body })));
    const err = raw.error ? new Error(raw.error) : null, res = err ? undefined : wrap(raw);
    if (cb) { cb(err, res); return; }
    return err ? Promise.reject(err) : Promise.resolve(res);
  };
  const wrap = (raw) => { const r = responseObject(raw); r.to = new Assertion(r); r.to._show = "the response"; return r; };

  const pm = {
    info: { requestName: S.info.request_name, requestId: S.info.request_id, iteration: S.info.iteration, iterationCount: S.info.iterations, eventName: S.response ? "test" : "prerequest" },
    environment: { ...store(S.env), name: S.env_name || undefined }, globals: store(S.globals), collectionVariables: store(S.collection), iterationData: store(S.data),
    variables: { ...store(S.local), get: lookup, has: (k) => lookup(k) !== undefined, toObject: () => ({ ...S.globals, ...S.collection, ...S.env, ...S.data, ...S.local }) },
    test, sendRequest,
    expect: (v) => new Assertion(v),
  };
  pm.expect.fail = (m) => { throw new Error(m ?? "failed"); };
  if (S.request) {
    const r = S.request;
    pm.request = {
      get method() { return r.method; }, set method(v) { r.method = v; },
      get url() { return urlObject(() => r.url, (v) => { r.url = String(v); }); }, set url(v) { r.url = String(v); },
      headers: headerList(r.headers),
      body: { mode: "raw", get raw() { return r.body ?? ""; }, set raw(v) { r.body = str(v); }, update: (v) => { r.body = typeof v === "string" ? v : str(v.raw); }, toString: () => r.body ?? "" },
      addHeader: (h) => pm.request.headers.add(h), removeHeader: (k) => pm.request.headers.remove(k),
    };
    globalThis.request = { id: S.info.request_id, name: S.info.request_name, method: r.method, url: r.url, data: r.body ?? "", headers: Object.fromEntries(r.headers) };
  }
  globalThis.tests = {};
  if (S.response) {
    pm.response = wrap(S.response);
    globalThis.responseBody = S.response.body;
    globalThis.responseCode = { code: S.response.code, name: S.response.status };
    globalThis.responseTime = S.response.time;
    globalThis.responseHeaders = Object.fromEntries(S.response.headers);
  }
  globalThis.pm = pm;
  globalThis.postman = {
    setEnvironmentVariable: pm.environment.set, getEnvironmentVariable: pm.environment.get, clearEnvironmentVariable: pm.environment.unset,
    setGlobalVariable: pm.globals.set, getGlobalVariable: pm.globals.get, clearGlobalVariable: pm.globals.unset,
    getResponseHeader: (k) => pm.response?.headers.get(k), setNextRequest: () => {},
  };
  globalThis.btoa = (s) => __b64(latinHex(String(s)));
  globalThis.atob = (s) => hexLatin(__unb64(String(s)));

  // ---- CryptoJS: hashes, HMACs and encoders ------------------------------------
  const word = (h) => ({ __hex: h, sigBytes: h.length / 2, toString: (enc) => (enc ?? CryptoJS.enc.Hex).stringify(word(h)), concat: (o) => word(h + o.__hex) });
  const toHex = (v) => (v && v.__hex !== undefined ? v.__hex : utf8Hex(String(v)));
  globalThis.CryptoJS = {
    enc: {
      Hex: { stringify: (w) => w.__hex, parse: (s) => word(s.toLowerCase()) },
      Base64: { stringify: (w) => __b64(w.__hex), parse: (s) => word(__unb64(s)) },
      Utf8: { stringify: (w) => hexUtf8(w.__hex), parse: (s) => word(utf8Hex(s)) },
      Latin1: { stringify: (w) => hexLatin(w.__hex), parse: (s) => word(latinHex(s)) },
    },
  };
  for (const a of ["MD5", "SHA1", "SHA256", "SHA384", "SHA512"]) {
    CryptoJS[a] = (d) => word(__hash(a, toHex(d), null));
    CryptoJS["Hmac" + a] = (d, k) => word(__hash(a, toHex(d), toHex(k)));
  }
  for (const a of ["AES", "TripleDES", "DES"]) {
    const no = () => { throw new Error(`CryptoJS.${a} is not supported yet`); };
    CryptoJS[a] = { encrypt: no, decrypt: no };
  }
  // ---- require: small ones are ours, the big ones load when first asked for ------
  const loaded = {
    "crypto-js": () => CryptoJS,
    chai: () => ({ expect: pm.expect }),
    uuid: () => ({ v4: () => __dynamic("$guid") }),
    atob: () => atob,
    btoa: () => btoa,
  };
  for (const n of ["moment", "lodash"]) {
    loaded[n] = () => {
      const module = { exports: {} };
      new Function("module", "exports", __library(n))(module, module.exports);
      loaded[n] = () => module.exports;
      return module.exports;
    };
  }
  globalThis.require = (n) => {
    if (Object.hasOwn(loaded, n)) return loaded[n]();
    throw new Error(`The module '${n}' is not included. Scripts can use ${Object.keys(loaded).join(", ")}`);
  };
  let asking = false;
  Object.defineProperty(globalThis, "_", {
    configurable: true,
    get: () => {
      // lodash itself looks for an older `_` while it loads.
      if (asking) return undefined;
      asking = true;
      try { return require("lodash"); } finally { asking = false; }
    },
    set: (value) => Object.defineProperty(globalThis, "_", { value, writable: true, configurable: true }),
  });

  globalThis.__finish = () => {
    for (const [name, v] of Object.entries(globalThis.tests)) S.tests.push({ name, passed: !!v, message: v ? "" : "is falsy" });
    return JSON.stringify(S);
  };
})();
