import assert from 'node:assert/strict';
import test from 'node:test';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const host = require('./musickit-host.js');

const PLAYBACK_STATES = {
  none: 0,
  loading: 1,
  playing: 2,
  paused: 3,
  stopped: 4,
  ended: 5,
  waiting: 8,
  completed: 10,
};

function makeFakeWindow(overrides = {}) {
  return {
    MusicKit: {
      version: '3.2646.0',
      PlaybackStates: PLAYBACK_STATES,
      PlaybackType: { preview: 'preview', full: 'full' },
    },
    ...overrides,
  };
}

function makeFakeInstance(overrides = {}) {
  const listeners = new Map();
  const calls = [];
  const inst = {
    isAuthorized: true,
    musicUserToken: 'mut-initial',
    volume: 1,
    currentPlaybackTime: 0,
    playbackState: PLAYBACK_STATES.none,
    nowPlayingItem: {
      id: '123',
      playbackType: 'full',
      attributes: { isPlayable: true, durationInMillis: 240000 },
    },
    addEventListener(name, fn) {
      if (!listeners.has(name)) listeners.set(name, []);
      listeners.get(name).push(fn);
    },
    emit(name, payload) {
      for (const fn of listeners.get(name) || []) {
        fn(payload);
      }
    },
    async hasMusicSubscription() {
      return true;
    },
    async setQueue(opt) {
      calls.push(['setQueue', opt]);
      // Real MusicKit v3 stops the prior track (state = 4) inside setQueue().
      inst.playbackState = PLAYBACK_STATES.stopped;
      inst.emit('playbackStateDidChange');
    },
    async play() {
      calls.push(['play']);
      inst.playbackState = PLAYBACK_STATES.loading;
      inst.emit('playbackStateDidChange');
      inst.playbackState = PLAYBACK_STATES.playing;
      inst.emit('playbackStateDidChange');
    },
    async pause() {
      calls.push(['pause']);
      inst.playbackState = PLAYBACK_STATES.paused;
      inst.emit('playbackStateDidChange');
    },
    async stop() {
      calls.push(['stop']);
      inst.playbackState = PLAYBACK_STATES.stopped;
      inst.emit('playbackStateDidChange');
    },
    async seekToTime(sec) {
      calls.push(['seekToTime', sec]);
    },
    async authorize() {
      calls.push(['authorize']);
      inst.isAuthorized = true;
      inst.musicUserToken = 'mut-authorized';
    },
    ...overrides,
  };
  return { inst, calls };
}

test('toMusicKitId strips catalog prefix and preserves i.<id>', () => {
  assert.equal(host.toMusicKitId('catalog:123456'), '123456');
  assert.equal(host.toMusicKitId('i.xrXvEWLtM9aZvbJ'), 'i.xrXvEWLtM9aZvbJ');
  assert.equal(host.toMusicKitId('catalog:catalog:1'), 'catalog:1');
});

test('classifyError maps CONTENT_RESTRICTED to contentRestricted, never notAuthorized', () => {
  assert.equal(
    host.classifyError({ name: 'CONTENT_RESTRICTED', errorCode: 'CONTENT_RESTRICTED', message: 'FB12353357' }),
    'contentRestricted',
  );
  assert.equal(
    host.classifyError({ name: 'AUTHORIZATION_ERROR', message: 'HTTP 401' }),
    'notAuthorized',
  );
  assert.equal(
    host.classifyError({ name: 'MediaKeyError', message: 'Widevine license failed' }),
    'cdmLicense',
  );
});

test('probeEmeCapabilities checks persistentState required, SW_SECURE_CRYPTO, and Widevine pass/fail', async () => {
  const seen = [];
  const nav = {
    async requestMediaKeySystemAccess(ks, config) {
      seen.push({ ks, config });
      if (ks === 'com.widevine.alpha') {
        return {
          keySystem: ks,
          async createMediaKeys() {
            return {};
          },
        };
      }
      throw new Error(`unexpected key system: ${ks}`);
    },
  };
  const report = await host.probeEmeCapabilities(
    nav,
    { isTypeSupported: (t) => t.includes('mp4a.40.2') },
    { isSecureContext: true },
  );
  assert.equal(seen.length, 1);
  assert.equal(seen[0].ks, 'com.widevine.alpha');
  assert.equal(seen[0].config[0].persistentState, 'required');
  assert.equal(seen[0].config[0].audioCapabilities[0].robustness, 'SW_SECURE_CRYPTO');
  assert.equal(seen[0].config[0].videoCapabilities[0].robustness, 'SW_SECURE_CRYPTO');
  assert.equal(report.capabilityPassed, true);
  assert.equal(report.fullTrackVerified, false);
  assert.equal(report.eme.widevine.ok, true);

  const disabledReport = await host.probeEmeCapabilities(
    {
      async requestMediaKeySystemAccess() {
        throw new Error('Widevine CDM disabled');
      },
    },
    { isTypeSupported: (t) => t.includes('mp4a.40.2') },
    { isSecureContext: true },
  );
  assert.equal(disabledReport.capabilityPassed, false);
  assert.equal(disabledReport.eme.widevine.ok, false);
});

test('P0-1 & P1-1: only completed (10) emits trackEnded, Rust advances queue, and Next emits zero trackEnded', async () => {
  const sent = [];
  const { inst, calls } = makeFakeInstance();
  const ctrl = host.createHostController({
    window: makeFakeWindow(),
    navigator: {},
    MediaSource: {},
    send: (msg) => sent.push(msg),
    loadMusicKit: async () => inst,
    setInterval: () => 1,
    clearInterval: () => {},
  });

  await ctrl.handleInit({ mode: 'play', developerToken: 'dev.tok.jwt', userToken: 'mut-1' });
  await ctrl.handleCommand({
    host: 'appleMusic',
    revision: 7,
    actions: [
      { action: 'set', ids: ['catalog:A', 'catalog:B', 'catalog:C', 'i.D'] },
      { action: 'start' },
    ],
  });
  assert.deepEqual(calls[0], ['setQueue', { song: 'A' }]);

  // Simulate natural completion of A: 5 -> 4 -> 10.
  inst.playbackState = PLAYBACK_STATES.ended;
  inst.emit('playbackStateDidChange');
  inst.playbackState = PLAYBACK_STATES.stopped;
  inst.emit('playbackStateDidChange');
  assert.equal(sent.filter((m) => m.type === 'trackEnded').length, 0);

  inst.playbackState = PLAYBACK_STATES.completed;
  inst.emit('playbackStateDidChange');
  const endedEvents = sent.filter((m) => m.type === 'trackEnded');
  assert.equal(endedEvents.length, 1);
  assert.equal(endedEvents[0].rawKey, 'catalog:A');
  assert.equal(endedEvents[0].revision, 7);
  // JS must NOT locally advance to B or mark ended=true before Rust responds with syncQueue.
  assert.equal(ctrl.getState().currentLogicalIndex, 0);
  assert.equal(ctrl.getState().ended, false);

  // Rust replies with syncQueue advancing to B.
  await ctrl.handleSyncQueue({
    type: 'syncQueue',
    queueGen: 1,
    revision: 7,
    entries: [
      { rawKey: 'catalog:A', logicalIndex: 0, addedRevision: 7 },
      { rawKey: 'catalog:B', logicalIndex: 1, addedRevision: 7 },
      { rawKey: 'catalog:C', logicalIndex: 2, addedRevision: 7 },
      { rawKey: 'i.D', logicalIndex: 3, addedRevision: 7 },
    ],
    currentIndex: 1,
    positionMs: 0,
    gain: 1,
    playing: true,
    ended: false,
  });
  assert.equal(ctrl.getState().currentLogicalIndex, 1);

  // Pressing Next (Skip to C while B plays) triggers setQueue's internal state=4, zero trackEnded!
  const beforeEndedCount = sent.filter((m) => m.type === 'trackEnded').length;
  await ctrl.handleCommand({
    host: 'appleMusic',
    revision: 8,
    actions: [{ action: 'skip', index: 2, offsetMs: 0 }, { action: 'start' }],
  });
  assert.equal(sent.filter((m) => m.type === 'trackEnded').length, beforeEndedCount);
  assert.equal(ctrl.getState().currentLogicalIndex, 2);
});

test('P0-3: Stop arriving during await setQueue prevents play(), and rapid Skips only play final target', async () => {
  const sent = [];
  let releaseSetQueue;
  let markSetQueueEntered;
  const setQueueEntered = new Promise((r) => {
    markSetQueueEntered = r;
  });
  const gate = new Promise((r) => {
    releaseSetQueue = r;
  });
  const { inst, calls } = makeFakeInstance({
    async setQueue(opt) {
      calls.push(['setQueue', opt]);
      if (opt.song === 'A') {
        markSetQueueEntered();
        await gate;
      }
    },
  });
  const ctrl = host.createHostController({
    window: makeFakeWindow(),
    navigator: {},
    MediaSource: {},
    send: (msg) => sent.push(msg),
    loadMusicKit: async () => inst,
    setInterval: () => 1,
    clearInterval: () => {},
  });

  await ctrl.handleInit({ mode: 'play', developerToken: 'dev.tok.jwt' });
  const pStart = ctrl.handleCommand({
    host: 'appleMusic',
    revision: 1,
    actions: [{ action: 'set', ids: ['catalog:A', 'catalog:B', 'catalog:C'] }, { action: 'start' }],
  });
  await setQueueEntered;
  const pStop = ctrl.handleCommand({
    host: 'appleMusic',
    revision: 2,
    actions: [{ action: 'stop' }],
  });
  releaseSetQueue();
  await Promise.all([pStart, pStop]);
  assert.equal(calls.some((c) => c[0] === 'setQueue' && c[1].song === 'A'), true);
  assert.equal(ctrl.getState().playing, false);
  assert.equal(calls.some((c) => c[0] === 'play'), false);

  // Rapid Skip A -> B -> C finishes playing C only.
  calls.length = 0;
  const p1 = ctrl.handleCommand({
    host: 'appleMusic',
    revision: 3,
    actions: [{ action: 'skip', index: 0, offsetMs: 0 }, { action: 'start' }],
  });
  const p2 = ctrl.handleCommand({
    host: 'appleMusic',
    revision: 4,
    actions: [{ action: 'skip', index: 1, offsetMs: 0 }, { action: 'start' }],
  });
  const p3 = ctrl.handleCommand({
    host: 'appleMusic',
    revision: 5,
    actions: [{ action: 'skip', index: 2, offsetMs: 0 }, { action: 'start' }],
  });
  await Promise.all([p1, p2, p3]);
  assert.equal(ctrl.getState().currentLogicalIndex, 2);
  assert.equal(ctrl.getState().playing, true);
  assert.deepEqual(calls.filter((c) => c[0] === 'setQueue').at(-1), ['setQueue', { song: 'C' }]);
});

test('P1-3: token injection suppresses userTokenDidChange echo', async () => {
  const sent = [];
  const { inst } = makeFakeInstance();
  Object.defineProperty(inst, 'musicUserToken', {
    get() {
      return this._tok || '';
    },
    set(val) {
      this._tok = val;
      inst.emit('userTokenDidChange');
    },
  });
  const ctrl = host.createHostController({
    window: makeFakeWindow(),
    navigator: {},
    MediaSource: {},
    send: (msg) => sent.push(msg),
    loadMusicKit: async () => inst,
    setInterval: () => 1,
    clearInterval: () => {},
  });

  await ctrl.handleInit({ mode: 'play', developerToken: 'dev.tok.jwt', userToken: 'mut-injected' });
  assert.equal(sent.filter((m) => m.type === 'userTokenChanged').length, 0);

  // External change afterward IS forwarded once.
  inst.musicUserToken = 'mut-external';
  assert.deepEqual(sent.filter((m) => m.type === 'userTokenChanged'), [
    { type: 'userTokenChanged', authorized: true, userToken: 'mut-external' },
  ]);
});

test('P1-5: noSubscription and playbackType=preview block playback without notAuthorized', async () => {
  const sent = [];
  const { inst, calls } = makeFakeInstance({
    async hasMusicSubscription() {
      return false;
    },
  });
  const ctrl = host.createHostController({
    window: makeFakeWindow(),
    navigator: {},
    MediaSource: {},
    send: (msg) => sent.push(msg),
    loadMusicKit: async () => inst,
    setInterval: () => 1,
    clearInterval: () => {},
  });

  await ctrl.handleInit({ mode: 'play', developerToken: 'dev.tok.jwt' });
  await ctrl.handleCommand({
    host: 'appleMusic',
    revision: 1,
    actions: [{ action: 'set', ids: ['i.lib1'] }, { action: 'start' }],
  });
  assert.equal(calls.some((c) => c[0] === 'play'), false);
  const subErr = sent.find((m) => m.type === 'error');
  assert.equal(subErr.category, 'noSubscription');

  // Explicit playbackType=preview is blocked, short legit track is NOT blocked.
  const sent2 = [];
  const { inst: inst2, calls: calls2 } = makeFakeInstance({
    nowPlayingItem: {
      id: 'short-legit',
      playbackType: 'full',
      attributes: { isPlayable: true, durationInMillis: 25000 },
    },
  });
  const ctrl2 = host.createHostController({
    window: makeFakeWindow(),
    navigator: {},
    MediaSource: {},
    send: (msg) => sent2.push(msg),
    loadMusicKit: async () => inst2,
    setInterval: () => 1,
    clearInterval: () => {},
  });
  await ctrl2.handleInit({ mode: 'play', developerToken: 'dev.tok.jwt' });
  await ctrl2.handleCommand({
    host: 'appleMusic',
    revision: 1,
    actions: [{ action: 'set', ids: ['catalog:short'] }, { action: 'start' }],
  });
  assert.equal(calls2.some((c) => c[0] === 'play'), true);

  inst2.nowPlayingItem = { id: 'p1', playbackType: 'preview', attributes: { isPlayable: true } };
  await ctrl2.handleCommand({
    host: 'appleMusic',
    revision: 2,
    actions: [{ action: 'set', ids: ['catalog:preview'] }, { action: 'start' }],
  });
  assert.equal(sent2.find((m) => m.type === 'error').category, 'unplayable');
});

test('controller reports setterUnsupported, normalizes auth errors, and maps CONTENT_RESTRICTED', async () => {
  const sent = [];
  const { inst } = makeFakeInstance();
  Object.defineProperty(inst, 'musicUserToken', {
    get() {
      return '';
    },
    set() {
      throw new TypeError('read-only');
    },
  });
  const ctrl = host.createHostController({
    window: makeFakeWindow(),
    navigator: {},
    MediaSource: {},
    send: (msg) => sent.push(msg),
    loadMusicKit: async () => inst,
    setInterval: () => 1,
    clearInterval: () => {},
  });

  await ctrl.handleInit({ mode: 'play', developerToken: 'dev.tok.jwt', userToken: 'mut-new' });
  assert.ok(sent.some((m) => m.type === 'setterUnsupported'));

  const sentAuth = [];
  const { inst: instAuth } = makeFakeInstance({
    async hasMusicSubscription() {
      return false;
    },
  });
  const ctrlAuth = host.createHostController({
    window: makeFakeWindow(),
    navigator: {},
    MediaSource: {},
    send: (msg) => sentAuth.push(msg),
    loadMusicKit: async () => instAuth,
    setInterval: () => 1,
    clearInterval: () => {},
  });
  await ctrlAuth.handleInit({ mode: 'auth', developerToken: 'dev.tok.jwt' });
  const ok = await ctrlAuth.handleAuthorize();
  assert.equal(ok, false);
  assert.equal(sentAuth.find((m) => m.type === 'authResult').error, 'account_unavailable');
  assert.equal(host.normalizeAuthError(new Error('USER_CANCELLED')), 'auth_failed');

  const sent3 = [];
  const { inst: inst3 } = makeFakeInstance({
    async setQueue() {
      const err = new Error('Content restricted');
      err.name = 'CONTENT_RESTRICTED';
      err.errorCode = 'CONTENT_RESTRICTED';
      throw err;
    },
  });
  const ctrl3 = host.createHostController({
    window: makeFakeWindow(),
    navigator: {},
    MediaSource: {},
    send: (msg) => sent3.push(msg),
    loadMusicKit: async () => inst3,
    setInterval: () => 1,
    clearInterval: () => {},
  });
  await ctrl3.handleInit({ mode: 'play', developerToken: 'dev.tok.jwt' });
  await ctrl3.handleCommand({
    host: 'appleMusic',
    revision: 3,
    actions: [{ action: 'set', ids: ['catalog:bad', 'catalog:next'] }, { action: 'start' }],
  });
  const err3 = sent3.find((m) => m.type === 'error');
  assert.equal(err3.category, 'contentRestricted');
  assert.equal(err3.revision, 3);
  assert.equal(err3.logicalIndex, 0);
});

test('controller handleSyncQueue restores exact queueGen, logicalIndex, addedRevision, and ended', async () => {
  const sent = [];
  const { inst, calls } = makeFakeInstance();
  const ctrl = host.createHostController({
    window: makeFakeWindow(),
    navigator: {},
    MediaSource: {},
    send: (msg) => sent.push(msg),
    loadMusicKit: async () => inst,
    setInterval: () => 1,
    clearInterval: () => {},
  });

  await ctrl.handleInit({ mode: 'play', developerToken: 'dev.tok.jwt' });
  await ctrl.handleSyncQueue({
    type: 'syncQueue',
    queueGen: 2,
    revision: 5,
    entries: [
      { rawKey: 'i.first', logicalIndex: 0, addedRevision: 2 },
      { rawKey: 'catalog:tail9', logicalIndex: 3, addedRevision: 5 },
    ],
    currentIndex: 3,
    positionMs: 4200,
    gain: 0.65,
    playing: true,
    ended: false,
  });

  assert.equal(ctrl.getState().queueGen, 2);
  assert.equal(ctrl.getState().latestRevision, 5);
  assert.equal(ctrl.getState().currentLogicalIndex, 3);
  assert.equal(inst.volume, 0.65);
  assert.deepEqual(calls[0], ['setQueue', { song: 'tail9' }]);
  assert.deepEqual(calls[1], ['seekToTime', 4.2]);
  const progress = sent.find((m) => m.type === 'progress');
  assert.equal(progress.queueGen, 2);
  assert.equal(progress.revision, 5);
  assert.equal(progress.logicalIndex, 3);
  assert.equal(progress.addedRevision, 5);
  assert.equal(progress.rawKey, 'catalog:tail9');

  // Stop without skip reports actual currentPlaybackTime.
  inst.currentPlaybackTime = 12.34;
  await ctrl.handleCommand({
    host: 'appleMusic',
    revision: 6,
    actions: [{ action: 'stop' }],
  });
  assert.equal(sent.at(-1).positionMs, 12340);

  // Sync ended=true -> subsequent non-set batch emits trackEnded.
  await ctrl.handleSyncQueue({
    type: 'syncQueue',
    queueGen: 2,
    revision: 7,
    entries: [{ rawKey: 'catalog:tail9', logicalIndex: 3, addedRevision: 5 }],
    currentIndex: 3,
    positionMs: 0,
    gain: 0.65,
    playing: false,
    ended: true,
  });
  assert.equal(ctrl.getState().ended, true);
  await ctrl.handleCommand({
    host: 'appleMusic',
    revision: 8,
    actions: [{ action: 'setGain', gain: 0.5 }],
  });
  assert.equal(sent.at(-1).type, 'trackEnded');
  assert.equal(sent.at(-1).revision, 8);
});

test('handleUpdateDeveloperToken is not cancelled by immediately following handleSyncQueue', async () => {
  const sent = [];
  const configured = [];
  const { inst: initialInst } = makeFakeInstance();
  const { inst: refreshedInst, calls: refreshedCalls } = makeFakeInstance();
  const win = makeFakeWindow();
  win.MusicKit.configure = async (opts) => {
    configured.push(opts.developerToken);
    return refreshedInst;
  };
  const ctrl = host.createHostController({
    window: win,
    navigator: {},
    MediaSource: {},
    send: (msg) => sent.push(msg),
    loadMusicKit: async () => initialInst,
    setInterval: () => 1,
    clearInterval: () => {},
  });

  await ctrl.handleInit({ mode: 'play', developerToken: 'dev-1', userToken: 'mut-1' });
  // Fire both without awaiting update first (matches Rust actor back-to-back send).
  const pUpdate = ctrl.handleUpdateDeveloperToken('dev-2');
  const pSync = ctrl.handleSyncQueue({
    type: 'syncQueue',
    queueGen: 1,
    revision: 1,
    entries: [{ rawKey: 'catalog:after-rotate', logicalIndex: 0, addedRevision: 1 }],
    currentIndex: 0,
    positionMs: 0,
    gain: 1,
    playing: true,
    ended: false,
  });
  await Promise.all([pUpdate, pSync]);

  assert.deepEqual(configured, ['dev-2']);
  assert.deepEqual(refreshedCalls[0], ['setQueue', { song: 'after-rotate' }]);
  assert.equal(refreshedCalls.some((c) => c[0] === 'play'), true);
});

test('R2-1: completed track keeps desiredPlaying so Skip without start resumes playback', async () => {
  const sent = [];
  const { inst, calls } = makeFakeInstance();
  const ctrl = host.createHostController({
    window: makeFakeWindow(),
    navigator: {},
    MediaSource: {},
    send: (msg) => sent.push(msg),
    loadMusicKit: async () => inst,
    setInterval: () => 1,
    clearInterval: () => {},
  });

  await ctrl.handleInit({ mode: 'play', developerToken: 'dev-1', userToken: 'mut-1' });
  await ctrl.handleCommand({
    host: 'appleMusic',
    revision: 1,
    actions: [{ action: 'set', ids: ['catalog:A'] }, { action: 'start' }],
  });

  // Natural completion 5 -> 4 -> 10 emits trackEnded without clearing desiredPlaying.
  inst.playbackState = PLAYBACK_STATES.ended;
  inst.emit('playbackStateDidChange');
  inst.playbackState = PLAYBACK_STATES.stopped;
  inst.emit('playbackStateDidChange');
  inst.playbackState = PLAYBACK_STATES.completed;
  inst.emit('playbackStateDidChange');
  assert.equal(sent.filter((m) => m.type === 'trackEnded').length, 1);

  calls.length = 0;
  // Rust discards stale trackEnded and issues Skip without start.
  await ctrl.handleCommand({
    host: 'appleMusic',
    revision: 2,
    actions: [{ action: 'skip', index: 0, offsetMs: 5000 }],
  });

  assert.deepEqual(calls[0], ['setQueue', { song: 'A' }]);
  assert.deepEqual(calls[1], ['seekToTime', 5]);
  assert.equal(calls.some((c) => c[0] === 'play'), true);
  assert.equal(ctrl.getState().playing, true);
});

test('R2-3: mediaPlaybackError during load is preserved instead of masked by AbortError', async () => {
  // (a) MEDIA_LICENSE followed by AbortError -> cdmLicense (never unplayable).
  const sentA = [];
  const { inst: instA } = makeFakeInstance({
    async play() {
      instA.emit('mediaPlaybackError', { errorCode: 'MEDIA_LICENSE', message: 'license denied' });
      const abort = new Error('The play() request was interrupted');
      abort.name = 'AbortError';
      throw abort;
    },
  });
  const ctrlA = host.createHostController({
    window: makeFakeWindow(),
    navigator: {},
    MediaSource: {},
    send: (msg) => sentA.push(msg),
    loadMusicKit: async () => instA,
    setInterval: () => 1,
    clearInterval: () => {},
  });
  await ctrlA.handleInit({ mode: 'play', developerToken: 'dev-1', userToken: 'mut-1' });
  await ctrlA.handleCommand({
    host: 'appleMusic',
    revision: 1,
    actions: [{ action: 'set', ids: ['catalog:drm'] }, { action: 'start' }],
  });
  assert.equal(sentA.find((m) => m.type === 'error').category, 'cdmLicense');

  // (b) AUTHORIZATION_ERROR followed by AbortError -> notAuthorized.
  const sentB = [];
  const { inst: instB } = makeFakeInstance({
    async play() {
      instB.emit('mediaPlaybackError', { errorCode: 'AUTHORIZATION_ERROR', message: '401' });
      const abort = new Error('The play() request was interrupted');
      abort.name = 'AbortError';
      throw abort;
    },
  });
  const ctrlB = host.createHostController({
    window: makeFakeWindow(),
    navigator: {},
    MediaSource: {},
    send: (msg) => sentB.push(msg),
    loadMusicKit: async () => instB,
    setInterval: () => 1,
    clearInterval: () => {},
  });
  await ctrlB.handleInit({ mode: 'play', developerToken: 'dev-1', userToken: 'mut-1' });
  await ctrlB.handleCommand({
    host: 'appleMusic',
    revision: 1,
    actions: [{ action: 'set', ids: ['catalog:auth'] }, { action: 'start' }],
  });
  assert.equal(sentB.find((m) => m.type === 'error').category, 'notAuthorized');
});

test('P2-4: Stop while hasMusicSubscription is pending preserves seek offsetMs on resume', async () => {
  const sent = [];
  let releaseSub;
  let markSubEntered;
  let subCalls = 0;
  const subEntered = new Promise((r) => {
    markSubEntered = r;
  });
  const subGate = new Promise((r) => {
    releaseSub = r;
  });
  const { inst, calls } = makeFakeInstance({
    async hasMusicSubscription() {
      subCalls += 1;
      if (subCalls === 1) {
        markSubEntered();
        await subGate;
      }
      return true;
    },
  });
  const ctrl = host.createHostController({
    window: makeFakeWindow(),
    navigator: {},
    MediaSource: {},
    send: (msg) => sent.push(msg),
    loadMusicKit: async () => inst,
    setInterval: () => 1,
    clearInterval: () => {},
  });

  await ctrl.handleInit({ mode: 'play', developerToken: 'dev-1', userToken: 'mut-1' });
  const pStart = ctrl.handleCommand({
    host: 'appleMusic',
    revision: 1,
    actions: [
      { action: 'set', ids: ['catalog:seek'] },
      { action: 'skip', index: 0, offsetMs: 60000 },
      { action: 'start' },
    ],
  });
  await subEntered;
  const pStop = ctrl.handleCommand({
    host: 'appleMusic',
    revision: 2,
    actions: [{ action: 'stop' }],
  });
  releaseSub();
  await Promise.all([pStart, pStop]);
  assert.equal(subCalls, 1);
  assert.equal(ctrl.getState().playing, false);
  assert.equal(ctrl.getState().loadedLogicalIndex, null);

  calls.length = 0;
  await ctrl.handleCommand({
    host: 'appleMusic',
    revision: 3,
    actions: [{ action: 'start' }],
  });
  assert.deepEqual(calls[0], ['setQueue', { song: 'seek' }]);
  assert.deepEqual(calls[1], ['seekToTime', 60]);
  assert.equal(calls.some((c) => c[0] === 'play'), true);
});

test('R3 P2: paused loaded track failing on resume does not double-emit AbortError', async () => {
  const sent = [];
  const { inst } = makeFakeInstance({
    async play() {
      inst.emit('mediaPlaybackError', { errorCode: 'AUTHORIZATION_ERROR', message: '401' });
      const abort = new Error('The play() request was interrupted');
      abort.name = 'AbortError';
      throw abort;
    },
  });
  const ctrl = host.createHostController({
    window: makeFakeWindow(),
    navigator: {},
    MediaSource: {},
    send: (msg) => sent.push(msg),
    loadMusicKit: async () => inst,
    setInterval: () => 1,
    clearInterval: () => {},
  });

  await ctrl.handleInit({ mode: 'play', developerToken: 'dev-1', userToken: 'mut-1' });
  await ctrl.handleSyncQueue({
    type: 'syncQueue',
    queueGen: 1,
    revision: 1,
    entries: [{ rawKey: 'catalog:resume', logicalIndex: 0, addedRevision: 1 }],
    currentIndex: 0,
    positionMs: 0,
    gain: 1,
    playing: false,
    ended: false,
  });
  // Load while paused via Skip without Start.
  await ctrl.handleCommand({
    host: 'appleMusic',
    revision: 2,
    actions: [{ action: 'skip', index: 0, offsetMs: 10000 }],
  });
  // Resume fails with mediaPlaybackError -> AbortError: must emit only one error (notAuthorized).
  await ctrl.handleCommand({
    host: 'appleMusic',
    revision: 3,
    actions: [{ action: 'start' }],
  });
  const errors = sent.filter((m) => m.type === 'error');
  assert.equal(errors.length, 1);
  assert.equal(errors[0].category, 'notAuthorized');
});
