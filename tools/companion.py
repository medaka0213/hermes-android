"""Local-only, time-limited bridge for a single Hermes hardware test session.
The Android side receives no gateway login, RPC transport or filesystem access.
"""
import argparse
import asyncio
import datetime
import hmac
import json
from pathlib import Path
import secrets
import signal
import ssl
import subprocess
import sys
import tempfile
import uuid
from urllib.parse import urlsplit

from aiohttp import web
from websockets.asyncio.client import connect
from trial import project, command

PACKAGE = 'io.github.medaka0213.hermes.trial'
PORT = 18964
TITLE = 'AQUOS · Android 実機試験'


def log(*args):
    print(datetime.datetime.now().astimezone().isoformat(timespec='milliseconds'), *args, flush=True)


def allow_event(sid, params):
    return params.get('session_id') == sid and params.get('type') in {
        'message.start', 'message.complete', 'clarify.request', 'clarify.settled', 'session.replay_gap'}


class Gateway:
    def __init__(self, ws, image):
        self.ws = ws
        self.image = image
        self.picture_bytes = b''
        self.sid = None
        self.requests = {}
        self.events = asyncio.Queue()
        self.version = 0
        self.condition = asyncio.Condition()
        self.state = {}
        self.lock = asyncio.Lock()

    async def rpc(self, method, **params):
        key = str(uuid.uuid4())
        future = asyncio.get_running_loop().create_future()
        self.requests[key] = future
        try:
            await self.ws.send(json.dumps(dict(jsonrpc='2.0', method=method, id=key, params=params)))
            return await asyncio.wait_for(future, 12)
        finally:
            self.requests.pop(key, None)

    async def receive(self):
        async for packet in self.ws:
            msg = json.loads(packet)
            pending = self.requests.get(msg.get('id'))
            if pending is not None and not pending.done():
                if 'error' in msg:
                    log('rpc error', msg['error'].get('code'))
                    pending.set_exception(ValueError('Gateway rejected request'))
                else:
                    pending.set_result(msg['result'])
            elif msg.get('method') == 'event' and self.sid and allow_event(self.sid, msg['params']):
                self.events.put_nowait(msg['params'])

    async def start(self, sid):
        contract = (await self.rpc('runtime.describe'))['session_create']
        if 'gui' not in contract['sources'] or 'toolsets' not in contract['parameters']:
            raise RuntimeError('Unsupported gateway')
        if not sid:
            new = await self.rpc('session.create', request_id=str(uuid.uuid4()), source='gui',
                                 title=TITLE, toolsets=['clarify'], client={'name':'hermes-android-trial','kind':'mobile'})
            sid = new['session_id']
        self.sid = sid
        await self.refresh()
        log('Trial session', self.sid)

    async def refresh(self, event=None):
        async with self.lock:
            snap = await self.rpc('session.resume', session_id=self.sid, display_projection=True)
            if snap['session_id'] != self.sid:
                raise RuntimeError('Session mismatch')
            state = project(snap, self.image)
            state.update(sid=self.sid, title=TITLE)
            kind = (event or {}).get('type')
            if 'question' in state:
                state.update(event='question:' + state['question']['prompt_id'], kind='question')
            elif event and kind == 'message.complete':
                payload = event.get('payload') or {}
                failed = payload.get('error') or payload.get('status') in ('failed','interrupted','cancelled')
                state.update(event='end:' + str(payload.get('admission_id') or event['seq']),
                             kind='error' if failed else 'done')
            elif not state['running'] and self.state.get('kind') in ('done','error'):
                state.update(event=self.state['event'], kind=self.state['kind'])
            async with self.condition:
                self.state = state
                self.version += 1
                self.condition.notify_all()
            log('state', kind or 'sync', 'running', state['running'], 'rows',
                [x['role'] for x in state['messages']], 'alert', state.get('kind','-'))

    async def observe(self):
        while True:
            event = await self.events.get()
            await self.refresh(event)

    async def send(self, body):
        async with self.lock:
            method, params = command(self.state, body)
            outcome = await self.rpc(method, session_id=self.sid, **params)
            if outcome.get('status') in ('already_resolved','rejected','stale_generation'):
                raise ValueError('question already settled')
            log('accepted', method)
        await self.refresh()

    async def stream(self, request):
        res = web.StreamResponse(headers={'Content-Type':'application/x-ndjson', 'Cache-Control':'no-store'})
        await res.prepare(request)
        log('Android connected')
        current = -1
        try:
            while True:
                async with self.condition:
                    if self.version == current:
                        try:
                            await asyncio.wait_for(self.condition.wait(), 10)
                        except asyncio.TimeoutError:
                            pass
                    data = '' if current == self.version else json.dumps(self.state,ensure_ascii=False)
                    current = self.version
                await res.write(data.encode() + b'\n')
        except ConnectionError:
            return res

    async def submit(self, request):
        try:
            body = await request.json()
            if not isinstance(body, dict) or body.get('sid') != self.sid:
                raise ValueError('invalid target')
            await self.send(body)
            return web.json_response({'accepted':True})
        except (ValueError, TypeError, KeyError):
            return web.Response(status=409)
        except asyncio.TimeoutError:
            return web.Response(status=504)

    async def picture(self, request):
        if self.image and any(m['role']=='image' for m in self.state['messages']):
            return web.Response(body=self.picture_bytes,content_type='image/png',headers={'Cache-Control':'no-store'})
        raise web.HTTPNotFound()


async def console(gw, stop):
    while True:
        line = await asyncio.to_thread(sys.stdin.readline)
        if not line or line.strip() == 'quit':
            stop.set()
            return
        if line.strip() == 'sync':
            await gw.refresh()
            continue
        if line.strip() == 'check':
            log('transcript',[(r['role'],len(r.get('text',''))) for r in gw.state['messages']])
            continue
        if line.strip() == 'ask' and gw.image:
            text = ('Android の実機試験です。まず clarify ツールで「表示を確認する色は？」と一度だけ質問してください。'
                    '回答が届くまで待ち、回答後は「（選ばれた色）で確認しました。」と返信し、'
                    '次の行にこの検証用画像を指定の表記そのままで添えてください。画像は用意済みです。\nMEDIA:' + str(gw.image))
        elif line.strip() == 'image' and gw.image:
            text = 'Android の画像閲覧試験です。「実機の表示を確認してください。」に続けて次の行をそのまま返してください。\nMEDIA:' + str(gw.image)
        else:
            log('Commands: ask / image / sync / check / quit')
            continue
        try:
            await gw.send({'text':text, 'id':str(uuid.uuid4())})
        except ValueError:
            log('Busy or rejected')


def make_tls(directory):
    cert, key = directory/'trial.pem', directory/'trial.key'
    subprocess.run(['openssl','req','-newkey','ec','-pkeyopt','ec_paramgen_curve:P-256','-nodes',
                    '-x509','-days','1','-subj','/CN=127.0.0.1','-addext','subjectAltName=IP:127.0.0.1',
                    '-out',cert,'-keyout',key],check=True,stderr=subprocess.DEVNULL)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    context.load_cert_chain(cert,key)
    return context, cert.read_text()


async def run(args, directory):
    def adb(*parts, data=None):
        return subprocess.run(['adb','-s',args.serial,*parts],check=True,input=data,stdout=subprocess.PIPE,timeout=10).stdout

    if adb('get-state').strip() != b'device':
        raise RuntimeError('Device not authorized')
    config = json.loads(subprocess.check_output(['hermes','gateway','attach','--json'],stderr=subprocess.DEVNULL))
    destination = urlsplit(config['url'])
    if destination.scheme != 'ws' or destination.hostname not in ('127.0.0.1','::1'):
        raise RuntimeError('Local gateway required')
    async with connect(config['url'],subprotocols=config['protocols'],proxy=None,max_size=8_000_000) as ws:
        if ws.subprotocol != config['protocol']:
            raise RuntimeError('Gateway protocol mismatch')
        del config
        gw = Gateway(ws,args.image)
        if args.image:
            gw.picture_bytes = args.image.read_bytes()
            if not gw.picture_bytes.startswith(b'\x89PNG\r\n\x1a\n') or len(gw.picture_bytes)>4_000_000:
                raise ValueError('Designated test image must be a PNG of at most 4MB')
        reader = asyncio.create_task(gw.receive())
        await gw.start(args.session)
        observer = asyncio.create_task(gw.observe())
        tls, pem = make_tls(directory)
        pairing = secrets.token_urlsafe(32)

        @web.middleware
        async def authorized(request,handler):
            if not hmac.compare_digest(request.headers.get('Authorization','').encode(),('Bearer '+pairing).encode()):
                raise web.HTTPForbidden()
            return await handler(request)

        app = web.Application(middlewares=[authorized],client_max_size=24_576)
        app.router.add_get('/events',gw.stream)
        app.router.add_post('/send',gw.submit)
        app.router.add_get('/image',gw.picture)
        runner = web.AppRunner(app,access_log=None,shutdown_timeout=1)
        await runner.setup()
        site = web.TCPSite(runner,'127.0.0.1',0,ssl_context=tls)
        await site.start()
        internal_port = runner.addresses[0][1]
        adb('reverse','--no-rebind',f'tcp:{PORT}',f'tcp:{internal_port}')
        try:
            provision = json.dumps(dict(certificate=pem,auth=pairing,sid=gw.sid)).encode()
            adb('shell','-T',f"run-as {PACKAGE} sh -c 'umask 077; mkdir -p files; cat > files/channel.json'",data=provision)
            log('Trial ready. Commands: ask / image / sync / check / quit')
            stop = asyncio.Event()
            for sig in (signal.SIGINT,signal.SIGTERM):
                asyncio.get_running_loop().add_signal_handler(sig,stop.set)
            tasks=[reader,observer,asyncio.create_task(console(gw,stop)),asyncio.create_task(stop.wait())]
            done, _ = await asyncio.wait(tasks,return_when=asyncio.FIRST_COMPLETED,timeout=1800)
            for job in tasks:
                if not job.done():job.cancel()
            for job in done:
                job.result()
        finally:
            await runner.cleanup()
            try:
                adb('reverse','--remove',f'tcp:{PORT}')
            finally:
                adb('shell','run-as',PACKAGE,'rm','-f','files/channel.json')
            log('Trial closed')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--serial',required=True)
    parser.add_argument('--session', help='Resume only a dedicated test session created with toolsets=[clarify]')
    parser.add_argument('--image',type=Path,help='One explicitly selected, pre-rendered PNG for the media test')
    args = parser.parse_args()
    if args.image:args.image = args.image.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='hermes-trial-') as tmp:
        asyncio.run(run(args,Path(tmp)))