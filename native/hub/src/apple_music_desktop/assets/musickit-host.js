/*
 * Shared MusicKit JS v3 host for Rune desktop Apple Music playback.
 *
 * Security & compliance invariants:
 *   - Dynamically loads MusicKit JS v3 only from Apple's official CDN after mutual HMAC auth.
 *   - Zero inline scripts/styles; zero UA spoofing; zero CDM copying or redistribution.
 *   - Never exposes developerToken, musicUserToken, or bootstrap secret K in URLs or logs.
 *   - Preserves (rawKey, logicalIndex, addedRevision, queueGen) and always reports rawKey and
 *     latest applied revision.
 *   - Uses MusicKit JS v3's real PlaybackStates enum (stopped=4, ended=5, completed=10).
 *   - Serializes all async MusicKit mutations with monotonic loadToken + desiredPlaying guards.
 *   - Rust Supervisor is the single queue authority: on natural completion JS emits trackEnded
 *     and waits for Rust's authoritative syncQueue (never advances locally).
 *   - Self-closes 3 seconds after WebSocket disconnect.
 */
(function (root) {
  'use strict';

  const MUSICKIT_CDN_URL = 'https://js-cdn.music.apple.com/musickit/v3/musickit.js';
  const CATALOG_PREFIX = 'catalog:';
  const DISCONNECT_CLOSE_DELAY_MS = 3000;
  const PROGRESS_INTERVAL_MS = 2000;
  const DEFAULT_COMPLETED_STATE = 10;

  const EME_CANDIDATES = [
    { field: 'widevine', keySystem: 'com.widevine.alpha' },
    { field: 'playreadyRecommendation', keySystem: 'com.microsoft.playready.recommendation' },
    { field: 'playreadyLegacy', keySystem: 'com.microsoft.playready' },
  ];

  function buildEmeConfig() {
    return [
      {
        initDataTypes: ['cenc'],
        persistentState: 'required',
        audioCapabilities: [
          { contentType: 'audio/mp4; codecs="mp4a.40.2"', robustness: 'SW_SECURE_CRYPTO' },
        ],
        videoCapabilities: [
          { contentType: 'video/mp4; codecs="avc1.42E01E"', robustness: 'SW_SECURE_CRYPTO' },
        ],
      },
    ];
  }

  function bytesToHex(bytes) {
    let out = '';
    for (let i = 0; i < bytes.length; i++) {
      out += bytes[i].toString(16).padStart(2, '0');
    }
    return out;
  }

  function hexToBytes(hex) {
    if (typeof hex !== 'string' || hex.length === 0 || hex.length % 2 !== 0) {
      return null;
    }
    if (!/^[0-9a-fA-F]+$/.test(hex)) {
      return null;
    }
    const out = new Uint8Array(hex.length / 2);
    for (let i = 0; i < out.length; i++) {
      out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
    }
    return out;
  }

  function constantTimeEqualHex(a, b) {
    if (typeof a !== 'string' || typeof b !== 'string' || a.length !== b.length) {
      return false;
    }
    let diff = 0;
    const la = a.toLowerCase();
    const lb = b.toLowerCase();
    for (let i = 0; i < la.length; i++) {
      diff |= la.charCodeAt(i) ^ lb.charCodeAt(i);
    }
    return diff === 0;
  }

  async function hmacSha256Hex(subtle, keyBytes, message) {
    const cryptoKey = await subtle.importKey(
      'raw',
      keyBytes,
      { name: 'HMAC', hash: 'SHA-256' },
      false,
      ['sign'],
    );
    const encoded = new TextEncoder().encode(message);
    const sig = await subtle.sign('HMAC', cryptoKey, encoded);
    return bytesToHex(new Uint8Array(sig));
  }

  /**
   * Translates a Rune track key to the MusicKit JS v3 song identifier.
   * Strips `catalog:` for catalog items and passes library `i.<id>` unchanged.
   */
  function toMusicKitId(rawKey) {
    if (typeof rawKey !== 'string') return '';
    if (rawKey.startsWith(CATALOG_PREFIX)) {
      return rawKey.slice(CATALOG_PREFIX.length);
    }
    return rawKey;
  }

  function sanitizeError(err) {
    const name = err && err.name ? String(err.name) : null;
    const errorCode = err && err.errorCode ? String(err.errorCode) : null;
    const message = String((err && err.message) || err || '');
    return { name, errorCode, message };
  }

  function classifyError(err) {
    const info = sanitizeError(err);
    const haystack = [info.name, info.errorCode, info.message]
      .filter(Boolean)
      .join(' ')
      .toUpperCase();
    if (haystack.includes('CONTENT_RESTRICTED') || haystack.includes('FB12353357')) {
      return 'contentRestricted';
    }
    if (
      haystack.includes('NOT_AUTHORIZED') ||
      haystack.includes('AUTHORIZATION') ||
      haystack.includes('UNAUTHENTICATED') ||
      haystack.includes('401')
    ) {
      return 'notAuthorized';
    }
    if (
      haystack.includes('CDM') ||
      haystack.includes('WIDEVINE') ||
      haystack.includes('LICENSE') ||
      haystack.includes('MEDIAKEY') ||
      haystack.includes('DRM')
    ) {
      return 'cdmLicense';
    }
    if (haystack.includes('NETWORK') || haystack.includes('OFFLINE') || haystack.includes('FETCH')) {
      return 'network';
    }
    return 'unplayable';
  }

  function normalizeAuthError(err) {
    const info = sanitizeError(err);
    const haystack = [info.name, info.errorCode, info.message]
      .filter(Boolean)
      .join(' ')
      .toUpperCase();
    if (
      haystack.includes('SUBSCRIPTION') ||
      haystack.includes('ACCOUNT') ||
      haystack.includes('STOREFRONT') ||
      haystack.includes('INELIGIBLE') ||
      haystack.includes('UNAVAILABLE')
    ) {
      return 'account_unavailable';
    }
    return 'auth_failed';
  }

  function isItemPlayable(item) {
    if (!item) return true;
    const attrs = item.attributes;
    if (!attrs) return true;
    if (attrs.isPlayable === false) return false;
    if (attrs.playParams && attrs.playParams.isPlayable === false) return false;
    return true;
  }

  function isPreviewOnlyItem(item, win) {
    if (!item) return false;
    const previewType =
      win && win.MusicKit && win.MusicKit.PlaybackType && win.MusicKit.PlaybackType.preview;
    if (previewType !== undefined && item.playbackType === previewType) {
      return true;
    }
    if (String(item.playbackType || '').toLowerCase() === 'preview') {
      return true;
    }
    if (item.isPreview === true) return true;
    return Boolean(item.attributes && item.attributes.isPreview === true);
  }

  function completedPlaybackState(win) {
    const states = win && win.MusicKit && win.MusicKit.PlaybackStates;
    if (states && typeof states.completed === 'number') {
      return states.completed;
    }
    return DEFAULT_COMPLETED_STATE;
  }

  async function probeEmeCapabilities(nav, mediaSource, win) {
    const mseAac = Boolean(
      mediaSource &&
        typeof mediaSource.isTypeSupported === 'function' &&
        mediaSource.isTypeSupported('audio/mp4; codecs="mp4a.40.2"'),
    );
    const config = buildEmeConfig();
    const eme = {};
    for (const candidate of EME_CANDIDATES) {
      try {
        if (!nav || typeof nav.requestMediaKeySystemAccess !== 'function') {
          throw new Error('requestMediaKeySystemAccess unavailable');
        }
        const access = await nav.requestMediaKeySystemAccess(candidate.keySystem, config);
        const keys = await access.createMediaKeys();
        eme[candidate.field] = {
          ok: Boolean(keys),
          keySystem: access.keySystem || candidate.keySystem,
          name: null,
          message: null,
        };
      } catch (err) {
        const info = sanitizeError(err);
        eme[candidate.field] = {
          ok: false,
          keySystem: candidate.keySystem,
          name: info.name,
          message: info.message,
        };
      }
      if (candidate.field === 'widevine' && eme.widevine.ok) {
        for (const rest of EME_CANDIDATES.slice(1)) {
          eme[rest.field] = {
            ok: false,
            keySystem: rest.keySystem,
            name: null,
            message: 'skipped_widevine_ok',
          };
        }
        break;
      }
    }
    const capabilityPassed = Boolean(
      win &&
        win.isSecureContext &&
        mseAac &&
        ((eme.widevine && eme.widevine.ok) ||
          (eme.playreadyRecommendation && eme.playreadyRecommendation.ok) ||
          (eme.playreadyLegacy && eme.playreadyLegacy.ok)),
    );
    return {
      isSecureContext: Boolean(win && win.isSecureContext),
      mseAac,
      eme,
      capabilityPassed,
      fullTrackVerified: false,
    };
  }

  /**
   * Builds the stateful MusicKit JS v3 host controller.
   */
  function createHostController(deps) {
    const win = deps.window;
    const nav = deps.navigator;
    const mediaSource = deps.MediaSource;
    const send = deps.send;
    const loadMusicKit = deps.loadMusicKit;
    const closeWindow = deps.closeWindow || (() => {});
    const setTimer = deps.setTimeout || setTimeout;
    const clearTimer = deps.clearTimeout || clearTimeout;
    const setPoll = deps.setInterval || setInterval;
    const clearPoll = deps.clearInterval || clearInterval;

    let mode = 'play';
    let instance = null;
    let queue = []; // [{ rawKey, logicalIndex, addedRevision, queueGen }]
    let queueGen = 0;
    let latestRevision = 0;
    let currentLogicalIndex = null;
    let loadedLogicalIndex = null;
    let loadToken = 0;
    let devTokenGen = 0;
    let loading = false;
    let desiredPlaying = false;
    let playing = false;
    let ended = false;
    let pendingSeekMs = 0;
    let gain = 1.0;
    let progressTimer = null;
    let disconnectTimer = null;
    let subscribed = false;
    let suppressTokenChangeEvent = false;
    let lastReportedUserToken = null;
    let pendingLoadError = null;
    let pendingLoadErrorToken = 0;
    let mkChain = Promise.resolve();

    function enqueueMk(fn) {
      const next = mkChain.then(fn, fn);
      mkChain = next.catch(() => {});
      return next;
    }

    function currentEntry() {
      if (currentLogicalIndex === null) return null;
      return queue.find((entry) => entry.logicalIndex === currentLogicalIndex) || null;
    }

    function entryByLogicalIndex(logicalIndex) {
      return queue.find((entry) => entry.logicalIndex === logicalIndex) || null;
    }

    function stopProgressTimer() {
      if (progressTimer !== null) {
        clearPoll(progressTimer);
        progressTimer = null;
      }
    }

    function startProgressTimer() {
      stopProgressTimer();
      progressTimer = setPoll(() => {
        if (loading || !playing || ended || !instance) return;
        const entry = currentEntry();
        if (!entry || loadedLogicalIndex !== entry.logicalIndex) return;
        const state = Number(instance.playbackState || 0);
        send({
          type: 'progress',
          queueGen: entry.queueGen,
          revision: latestRevision,
          addedRevision: entry.addedRevision,
          logicalIndex: entry.logicalIndex,
          rawKey: entry.rawKey,
          positionMs: Math.max(0, Math.round(Number(instance.currentPlaybackTime || 0) * 1000)),
          buffering: state === 1 || state === 8,
        });
      }, PROGRESS_INTERVAL_MS);
    }

    function emitItemFailed(entry, reason, detail) {
      playing = false;
      loading = false;
      loadedLogicalIndex = null;
      stopProgressTimer();
      send({
        type: 'error',
        queueGen: entry.queueGen,
        revision: latestRevision,
        addedRevision: entry.addedRevision,
        logicalIndex: entry.logicalIndex,
        rawKey: entry.rawKey,
        category: reason,
        detail: detail || null,
      });
    }

    async function checkCanPlayFullTrack(entry, myToken) {
      if (!instance) return true;
      if (typeof instance.hasMusicSubscription === 'function') {
        try {
          const hasSub = await instance.hasMusicSubscription();
          if (myToken !== loadToken) return false;
          if (hasSub === false) {
            emitItemFailed(entry, 'noSubscription', 'no_active_subscription');
            return false;
          }
        } catch {
          if (myToken !== loadToken) return false;
        }
      }
      const item = instance.nowPlayingItem;
      if (item && (!isItemPlayable(item) || isPreviewOnlyItem(item, win))) {
        emitItemFailed(entry, 'unplayable', 'preview_or_unplayable');
        return false;
      }
      return true;
    }

    async function loadEntrySerial(entry, offsetMs, autoPlay, myToken) {
      if (!instance || myToken !== loadToken) return;
      if (autoPlay && !desiredPlaying) return;
      pendingLoadError = null;
      pendingLoadErrorToken = myToken;

      const mkId = toMusicKitId(entry.rawKey);
      try {
        await instance.setQueue({ song: mkId });
        if (myToken !== loadToken) return;
        instance.volume = Math.min(1, Math.max(0, gain));

        if (!(await checkCanPlayFullTrack(entry, myToken))) {
          return;
        }
        if (myToken !== loadToken) return;

        if (offsetMs > 0 && typeof instance.seekToTime === 'function') {
          await instance.seekToTime(offsetMs / 1000);
          if (myToken !== loadToken) return;
        }
        loadedLogicalIndex = entry.logicalIndex;

        if (autoPlay && desiredPlaying) {
          await instance.play();
          if (myToken !== loadToken || !desiredPlaying) {
            if (instance && typeof instance.pause === 'function') {
              try {
                await instance.pause();
              } catch {
                // Ignore best-effort pause after cancellation.
              }
            }
            return;
          }
          if (pendingLoadErrorToken === myToken && pendingLoadError !== null) {
            const bufferedErr = pendingLoadError;
            pendingLoadError = null;
            const category = classifyError(bufferedErr);
            const info = sanitizeError(bufferedErr);
            emitItemFailed(entry, category, info.errorCode || info.name || info.message);
            return;
          }
          loading = false;
          playing = true;
          startProgressTimer();
          send({
            type: 'progress',
            queueGen: entry.queueGen,
            revision: latestRevision,
            addedRevision: entry.addedRevision,
            logicalIndex: entry.logicalIndex,
            rawKey: entry.rawKey,
            positionMs: offsetMs,
            buffering: false,
          });
        } else {
          loading = false;
          playing = false;
        }
      } catch (err) {
        if (myToken !== loadToken) return;
        const effectiveErr =
          pendingLoadErrorToken === myToken && pendingLoadError !== null
            ? pendingLoadError
            : err;
        pendingLoadError = null;
        const category = classifyError(effectiveErr);
        const info = sanitizeError(effectiveErr);
        emitItemFailed(entry, category, info.errorCode || info.name || info.message);
      }
    }

    function bindInstanceEvents() {
      if (!instance || subscribed || typeof instance.addEventListener !== 'function') {
        return;
      }
      subscribed = true;

      instance.addEventListener('userTokenDidChange', () => {
        if (suppressTokenChangeEvent) {
          return;
        }
        const token = instance && instance.musicUserToken ? String(instance.musicUserToken) : '';
        if (token === lastReportedUserToken) {
          return;
        }
        lastReportedUserToken = token;
        send({
          type: 'userTokenChanged',
          authorized: Boolean(instance && instance.isAuthorized && token),
          userToken: token || null,
        });
      });

      instance.addEventListener('mediaPlaybackError', (ev) => {
        if (loading) {
          if (pendingLoadErrorToken === loadToken && pendingLoadError === null) {
            pendingLoadError = ev;
          }
          return;
        }
        const entry = currentEntry();
        if (!entry || loadedLogicalIndex !== entry.logicalIndex) return;
        const category = classifyError(ev);
        const info = sanitizeError(ev);
        emitItemFailed(entry, category, info.errorCode || info.name || info.message);
      });

      instance.addEventListener('playbackStateDidChange', () => {
        if (!instance || loading) return;
        const entry = currentEntry();
        if (!entry || loadedLogicalIndex !== entry.logicalIndex) return;
        const state = Number(instance.playbackState || 0);
        const completed = completedPlaybackState(win);

        // MusicKit JS v3 emits stopped=4 during setQueue and 5 -> 4 -> 10 on natural completion.
        // Only `completed` (10) signals end-of-track; Rust supervisor is the single queue authority.
        if (state === completed && playing && !ended) {
          playing = false;
          loadedLogicalIndex = null;
          stopProgressTimer();
          send({
            type: 'trackEnded',
            queueGen: entry.queueGen,
            revision: latestRevision,
            addedRevision: entry.addedRevision,
            logicalIndex: entry.logicalIndex,
            rawKey: entry.rawKey,
          });
          return;
        }

        if (state === 1 || state === 8 || state === 2 || state === 3) {
          send({
            type: 'progress',
            queueGen: entry.queueGen,
            revision: latestRevision,
            addedRevision: entry.addedRevision,
            logicalIndex: entry.logicalIndex,
            rawKey: entry.rawKey,
            positionMs: Math.max(0, Math.round(Number(instance.currentPlaybackTime || 0) * 1000)),
            buffering: state === 1 || state === 8,
          });
        }
      });

      instance.addEventListener('nowPlayingItemDidChange', () => {
        if (!instance || loading || !playing) return;
        const entry = currentEntry();
        if (!entry || loadedLogicalIndex !== entry.logicalIndex) return;
        const item = instance.nowPlayingItem;
        if (item && (!isItemPlayable(item) || isPreviewOnlyItem(item, win))) {
          emitItemFailed(entry, 'unplayable', 'preview_or_unplayable');
        }
      });
    }

    async function tryInjectUserToken(userToken) {
      if (!instance || !userToken) return true;
      suppressTokenChangeEvent = true;
      try {
        instance.musicUserToken = userToken;
        lastReportedUserToken = userToken;
        if (!instance.isAuthorized) {
          send({ type: 'setterUnsupported', reason: 'isAuthorized_false_after_set' });
          return false;
        }
        return true;
      } catch (err) {
        const info = sanitizeError(err);
        send({
          type: 'setterUnsupported',
          reason: info.name || info.message || 'setter_threw',
        });
        return false;
      } finally {
        suppressTokenChangeEvent = false;
      }
    }

    async function handleInit(msg) {
      mode = msg.mode || 'play';

      if (mode === 'probe') {
        const report = await probeEmeCapabilities(nav, mediaSource, win);
        send({ type: 'probeResult', report });
        return report;
      }

      if (!msg.developerToken) {
        send({ type: 'initFailed', reason: 'missing_developer_token' });
        return null;
      }

      return enqueueMk(async () => {
        try {
          instance = await loadMusicKit(msg.developerToken);
        } catch (err) {
          const info = sanitizeError(err);
          send({
            type: 'initFailed',
            reason: info.name || info.message || 'musickit_load_failed',
          });
          return null;
        }

        lastReportedUserToken =
          instance && instance.musicUserToken ? String(instance.musicUserToken) : '';
        bindInstanceEvents();

        if (mode === 'play' && msg.userToken) {
          await tryInjectUserToken(msg.userToken);
        }

        send({
          type: 'ready',
          mode,
          authorized: Boolean(instance && instance.isAuthorized),
          musicKitVersion:
            win && win.MusicKit && win.MusicKit.version ? String(win.MusicKit.version) : null,
        });
        return true;
      });
    }

    async function handleAuthorize() {
      if (!instance) {
        send({ type: 'authResult', authorized: false, error: 'auth_failed' });
        return false;
      }
      try {
        await instance.authorize();
        if (typeof instance.hasMusicSubscription === 'function') {
          const hasSub = await instance.hasMusicSubscription();
          if (hasSub === false) {
            send({ type: 'authResult', authorized: false, error: 'account_unavailable' });
            return false;
          }
        }
        const token = instance.musicUserToken ? String(instance.musicUserToken) : '';
        const ok = Boolean(instance.isAuthorized && token);
        if (ok) {
          lastReportedUserToken = token;
        }
        send({
          type: 'authResult',
          authorized: ok,
          userToken: ok ? token : null,
          error: ok ? undefined : 'auth_failed',
        });
        if (ok) {
          setTimer(() => closeWindow(), 150);
        }
        return ok;
      } catch (err) {
        send({
          type: 'authResult',
          authorized: false,
          error: normalizeAuthError(err),
        });
        return false;
      }
    }

    function handleUpdateDeveloperToken(newToken) {
      if (!newToken) return Promise.resolve();
      // Independent generation counter so a following syncQueue incrementing loadToken
      // never cancels MusicKit.configure() before it finishes.
      const myDevGen = ++devTokenGen;
      loading = false;
      playing = false;
      loadedLogicalIndex = null;
      stopProgressTimer();

      return enqueueMk(async () => {
        if (myDevGen !== devTokenGen) return;
        try {
          if (win && win.MusicKit && typeof win.MusicKit.configure === 'function') {
            const prevUserToken =
              instance && instance.musicUserToken ? String(instance.musicUserToken) : '';
            instance = await win.MusicKit.configure({
              developerToken: newToken,
              app: { name: 'Rune', build: 'desktop' },
            });
            subscribed = false;
            lastReportedUserToken =
              instance && instance.musicUserToken ? String(instance.musicUserToken) : '';
            bindInstanceEvents();
            if (prevUserToken) {
              await tryInjectUserToken(prevUserToken);
            }
          }
        } catch {
          // Keep current session alive if reconfiguration fails; supervisor tracks token state.
        }
      });
    }

    function handleSyncQueue(msg) {
      if (!msg || typeof msg !== 'object') return Promise.resolve();
      const myToken = ++loadToken;
      queueGen = Number(msg.queueGen || 0);
      latestRevision = Number(msg.revision || 0);
      const entries = Array.isArray(msg.entries) ? msg.entries : [];
      queue = entries.map((e) => ({
        rawKey: String(e.rawKey),
        logicalIndex: Number(e.logicalIndex),
        addedRevision: Number(e.addedRevision),
        queueGen,
      }));
      currentLogicalIndex =
        msg.currentIndex === null || msg.currentIndex === undefined
          ? null
          : Number(msg.currentIndex);
      loadedLogicalIndex = null;
      pendingSeekMs = Math.max(0, Number(msg.positionMs || 0));
      gain = Math.min(1, Math.max(0, Number(msg.gain === undefined ? 1 : msg.gain)));
      ended = Boolean(msg.ended);
      desiredPlaying = Boolean(msg.playing) && !ended;
      playing = false;
      loading = Boolean(desiredPlaying && currentEntry());
      stopProgressTimer();

      if (instance) {
        instance.volume = gain;
      }

      const entry = currentEntry();
      if (!entry || !desiredPlaying) {
        return enqueueMk(async () => {
          if (myToken !== loadToken) return;
          if (instance && typeof instance.pause === 'function') {
            try {
              await instance.pause();
            } catch {
              // Ignore pause failures on idle sync.
            }
          }
        });
      }

      return enqueueMk(() => loadEntrySerial(entry, pendingSeekMs, true, myToken));
    }

    function handleCommand(cmd) {
      if (!cmd || !Array.isArray(cmd.actions)) return Promise.resolve();
      latestRevision = Number(cmd.revision || latestRevision);

      const hasSet = cmd.actions.some((a) => a && a.action === 'set');
      if (ended && !hasSet) {
        const last = queue.length > 0 ? queue[queue.length - 1] : null;
        if (last) {
          send({
            type: 'trackEnded',
            queueGen: last.queueGen,
            revision: latestRevision,
            addedRevision: last.addedRevision,
            logicalIndex: last.logicalIndex,
            rawKey: last.rawKey,
          });
        }
        return Promise.resolve();
      }

      let needLoad = false;
      let startRequested = false;
      let stopRequested = false;
      let clearRequested = false;
      let skippedInBatch = false;
      let seekOnlyTarget = null;
      let seekOnlyOffsetMs = 0;

      // Apply all state mutations synchronously before enqueueing any async MusicKit work.
      for (const action of cmd.actions) {
        if (!action || !action.action) continue;
        switch (action.action) {
          case 'set': {
            queueGen += 1;
            const ids = Array.isArray(action.ids) ? action.ids : [];
            queue = ids.map((rawKey, idx) => ({
              rawKey: String(rawKey),
              logicalIndex: idx,
              addedRevision: latestRevision,
              queueGen,
            }));
            currentLogicalIndex = queue.length > 0 ? 0 : null;
            loadedLogicalIndex = null;
            pendingSeekMs = 0;
            ended = false;
            needLoad = queue.length > 0;
            break;
          }
          case 'add': {
            const ids = Array.isArray(action.ids) ? action.ids : [];
            for (const rawKey of ids) {
              const nextIndex = queue.length > 0 ? queue[queue.length - 1].logicalIndex + 1 : 0;
              queue.push({
                rawKey: String(rawKey),
                logicalIndex: nextIndex,
                addedRevision: latestRevision,
                queueGen,
              });
            }
            break;
          }
          case 'remove': {
            const target = Number(action.index);
            if (currentLogicalIndex === target) {
              continue;
            }
            const pos = queue.findIndex((item) => item.logicalIndex === target);
            if (pos >= 0) {
              queue.splice(pos, 1);
            }
            break;
          }
          case 'clear': {
            queueGen += 1;
            queue = [];
            currentLogicalIndex = null;
            loadedLogicalIndex = null;
            desiredPlaying = false;
            playing = false;
            loading = false;
            ended = false;
            pendingSeekMs = 0;
            clearRequested = true;
            stopProgressTimer();
            break;
          }
          case 'skip': {
            const target = Number(action.index);
            const offsetMs = Math.max(0, Number(action.offsetMs || 0));
            const entry = entryByLogicalIndex(target);
            if (!entry) break;
            skippedInBatch = true;
            if (currentLogicalIndex === target && loadedLogicalIndex === target) {
              pendingSeekMs = offsetMs;
              seekOnlyTarget = target;
              seekOnlyOffsetMs = offsetMs;
            } else {
              currentLogicalIndex = target;
              loadedLogicalIndex = null;
              pendingSeekMs = offsetMs;
              ended = false;
              needLoad = true;
            }
            break;
          }
          case 'start': {
            startRequested = true;
            desiredPlaying = true;
            break;
          }
          case 'stop': {
            stopRequested = true;
            desiredPlaying = false;
            break;
          }
          case 'setGain': {
            gain = Math.min(1, Math.max(0, Number(action.gain || 0)));
            if (instance) {
              instance.volume = gain;
            }
            break;
          }
          default:
            break;
        }
      }

      if (clearRequested) {
        const myToken = ++loadToken;
        return enqueueMk(async () => {
          if (myToken !== loadToken) return;
          if (instance && typeof instance.stop === 'function') {
            try {
              await instance.stop();
            } catch {
              // Ignore stop failure during clear.
            }
          }
        });
      }

      if (stopRequested) {
        const myToken = ++loadToken;
        loading = false;
        playing = false;
        desiredPlaying = false;
        stopProgressTimer();
        const entry = currentEntry();
        const reportedPos = skippedInBatch
          ? pendingSeekMs
          : Math.max(0, Math.round(Number((instance && instance.currentPlaybackTime) || 0) * 1000));
        return enqueueMk(async () => {
          if (myToken !== loadToken) return;
          if (instance && typeof instance.pause === 'function') {
            try {
              await instance.pause();
            } catch {
              // Ignore pause failure.
            }
          }
          if (myToken !== loadToken) return;
          if (entry) {
            send({
              type: 'progress',
              queueGen: entry.queueGen,
              revision: latestRevision,
              addedRevision: entry.addedRevision,
              logicalIndex: entry.logicalIndex,
              rawKey: entry.rawKey,
              positionMs: reportedPos,
              buffering: false,
            });
          }
        });
      }

      const entry = currentEntry();
      if (!entry) return Promise.resolve();

      if (needLoad) {
        const myToken = ++loadToken;
        const autoPlay = startRequested || desiredPlaying;
        loading = true;
        playing = false;
        loadedLogicalIndex = null;
        stopProgressTimer();
        const offsetMs = pendingSeekMs;
        return enqueueMk(() => loadEntrySerial(entry, offsetMs, autoPlay, myToken));
      }

      if (seekOnlyTarget !== null && !startRequested) {
        const myToken = loadToken;
        const offsetMs = seekOnlyOffsetMs;
        return enqueueMk(async () => {
          if (myToken !== loadToken) return;
          if (instance && typeof instance.seekToTime === 'function') {
            await instance.seekToTime(offsetMs / 1000);
          }
        });
      }

      if (startRequested) {
        const myToken = ++loadToken;
        if (loadedLogicalIndex !== entry.logicalIndex) {
          loading = true;
          playing = false;
          loadedLogicalIndex = null;
          stopProgressTimer();
          const offsetMs = pendingSeekMs;
          return enqueueMk(() => loadEntrySerial(entry, offsetMs, true, myToken));
        }
        const shouldSeek = seekOnlyTarget !== null;
        const offsetMs = seekOnlyOffsetMs;
        return enqueueMk(async () => {
          if (myToken !== loadToken || !desiredPlaying) return;
          try {
            if (shouldSeek && instance && typeof instance.seekToTime === 'function') {
              await instance.seekToTime(offsetMs / 1000);
              if (myToken !== loadToken || !desiredPlaying) return;
            }
            if (instance && typeof instance.play === 'function') {
              await instance.play();
              if (myToken !== loadToken || !desiredPlaying) {
                if (instance && typeof instance.pause === 'function') {
                  try {
                    await instance.pause();
                  } catch {
                    // Ignore best-effort pause after cancellation.
                  }
                }
                return;
              }
              loading = false;
              playing = true;
              startProgressTimer();
            }
          } catch (err) {
            if (myToken !== loadToken || loadedLogicalIndex === null) return;
            const category = classifyError(err);
            const info = sanitizeError(err);
            emitItemFailed(entry, category, info.errorCode || info.name || info.message);
          }
        });
      }

      return Promise.resolve();
    }

    function onDisconnect() {
      loadToken += 1;
      desiredPlaying = false;
      loading = false;
      playing = false;
      stopProgressTimer();
      if (disconnectTimer === null) {
        disconnectTimer = setTimer(() => closeWindow(), DISCONNECT_CLOSE_DELAY_MS);
      }
    }

    function cancelDisconnectClose() {
      if (disconnectTimer !== null) {
        clearTimer(disconnectTimer);
        disconnectTimer = null;
      }
    }

    return {
      handleInit,
      handleAuthorize,
      handleUpdateDeveloperToken,
      handleSyncQueue,
      handleCommand,
      onDisconnect,
      cancelDisconnectClose,
      getState() {
        return {
          mode,
          queueGen,
          latestRevision,
          queue: queue.map((item) => ({ ...item })),
          currentLogicalIndex,
          loadedLogicalIndex,
          loading,
          desiredPlaying,
          playing,
          ended,
          gain,
        };
      },
    };
  }

  function loadMusicKitFromCdn(doc, win, developerToken) {
    return new Promise((resolve, reject) => {
      let configured = false;
      const configure = async () => {
        if (configured) return;
        configured = true;
        try {
          if (!win.MusicKit) {
            await new Promise((res) => doc.addEventListener('musickitloaded', res, { once: true }));
          }
          const inst = await win.MusicKit.configure({
            developerToken,
            app: { name: 'Rune', build: 'desktop' },
          });
          resolve(inst);
        } catch (err) {
          reject(err);
        }
      };

      const existing = doc.querySelector('script[src="' + MUSICKIT_CDN_URL + '"]');
      if (existing && win.MusicKit) {
        void configure();
        return;
      }
      doc.addEventListener('musickitloaded', () => void configure(), { once: true });
      const script = doc.createElement('script');
      script.src = MUSICKIT_CDN_URL;
      script.async = true;
      script.onload = () => {
        if (win.MusicKit) {
          void configure();
        }
      };
      script.onerror = () => reject(new Error('Failed to load MusicKit JS v3 from Apple CDN'));
      doc.head.appendChild(script);
    });
  }

  async function bootstrapBrowser() {
    if (!root || !root.document || !root.location || !root.crypto || !root.crypto.subtle) {
      return;
    }
    const doc = root.document;
    const statusEl = doc.getElementById('host-status');
    const authBtn = doc.getElementById('auth-btn');
    const errEl = doc.getElementById('host-error');

    const rawHash = root.location.hash ? root.location.hash.slice(1) : '';
    if (root.history && typeof root.history.replaceState === 'function') {
      root.history.replaceState(null, '', '/host');
    }

    const secretBytes = hexToBytes(rawHash);
    if (!secretBytes) {
      if (statusEl) statusEl.textContent = 'Invalid session bootstrap.';
      return;
    }

    const host = root.location.host;
    const port = root.location.port;
    const ws = new root.WebSocket('ws://' + host + '/ws');
    let authenticated = false;

    const sendJson = (obj) => {
      if (ws.readyState === 1) {
        ws.send(JSON.stringify(obj));
      }
    };

    const controller = createHostController({
      window: root,
      navigator: root.navigator,
      MediaSource: root.MediaSource,
      send: sendJson,
      loadMusicKit: (devToken) => loadMusicKitFromCdn(doc, root, devToken),
      closeWindow: () => {
        try {
          root.close();
        } catch {
          // Ignore close rejection.
        }
      },
    });

    if (authBtn) {
      authBtn.addEventListener('click', async () => {
        authBtn.disabled = true;
        if (errEl) {
          errEl.hidden = true;
          errEl.textContent = '';
        }
        const ok = await controller.handleAuthorize();
        if (!ok) {
          authBtn.disabled = false;
          if (errEl) {
            errEl.textContent = 'Sign-in did not complete. Please try again.';
            errEl.hidden = false;
          }
        }
      });
    }

    ws.addEventListener('message', async (ev) => {
      let msg;
      try {
        msg = JSON.parse(String(ev.data));
      } catch {
        return;
      }
      if (!msg || typeof msg.type !== 'string') return;

      if (!authenticated) {
        if (msg.type !== 'challenge' || !msg.serverNonce || !msg.serverProof) {
          ws.close();
          return;
        }
        const expectedServer = await hmacSha256Hex(
          root.crypto.subtle,
          secretBytes,
          'server:' + port + ':' + msg.serverNonce,
        );
        if (!constantTimeEqualHex(expectedServer, msg.serverProof)) {
          if (statusEl) statusEl.textContent = 'Host verification failed.';
          ws.close();
          return;
        }
        const clientProof = await hmacSha256Hex(
          root.crypto.subtle,
          secretBytes,
          'client:' + port + ':' + msg.serverNonce,
        );
        authenticated = true;
        controller.cancelDisconnectClose();
        sendJson({ type: 'clientProof', proof: clientProof });
        return;
      }

      switch (msg.type) {
        case 'init': {
          const ok = await controller.handleInit(msg);
          if (msg.mode === 'auth' && authBtn && statusEl) {
            statusEl.textContent = ok
              ? 'Sign in with your Apple Account to connect Apple Music to Rune.'
              : 'Apple Music could not initialize.';
            authBtn.hidden = !ok;
          } else if (statusEl) {
            statusEl.textContent = ok ? 'Apple Music ready.' : 'Apple Music unavailable.';
          }
          break;
        }
        case 'syncQueue':
          await controller.handleSyncQueue(msg);
          break;
        case 'command':
          await controller.handleCommand(msg.command);
          break;
        case 'updateDeveloperToken':
          await controller.handleUpdateDeveloperToken(msg.developerToken);
          break;
        case 'shutdown':
          controller.onDisconnect();
          ws.close();
          break;
        default:
          break;
      }
    });

    ws.addEventListener('close', () => {
      controller.onDisconnect();
    });
  }

  const exportsObj = {
    MUSICKIT_CDN_URL,
    DISCONNECT_CLOSE_DELAY_MS,
    buildEmeConfig,
    toMusicKitId,
    classifyError,
    normalizeAuthError,
    isItemPlayable,
    isPreviewOnlyItem,
    probeEmeCapabilities,
    createHostController,
    hmacSha256Hex,
    constantTimeEqualHex,
  };

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = exportsObj;
  } else {
    root.__runeMusicKitHost = exportsObj;
    if (root.document && root.document.readyState === 'loading') {
      root.document.addEventListener('DOMContentLoaded', () => void bootstrapBrowser());
    } else if (root.document) {
      void bootstrapBrowser();
    }
  }
})(typeof globalThis !== 'undefined' ? globalThis : window);
