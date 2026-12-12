"""One-session, short-lived Android hardware trial. No gateway credentials leave this PC."""
import re


def project(snapshot, image):
    rows = []
    for item in snapshot.get('display_messages') or snapshot.get('messages', []):
        role = item.get('role')
        if role not in ('user', 'assistant'):
            continue
        text = item.get('text') or item.get('content') or ''
        if isinstance(text, list):
            text = '\n'.join(p.get('text','') for p in text if isinstance(p, dict))
        if not isinstance(text, str):
            continue
        parts = re.split(r'(MEDIA:[^\s`]+)', text) if role == 'assistant' else [text]
        for part in parts:
            if role == 'assistant' and part.startswith('MEDIA:') and image and part == 'MEDIA:' + str(image):
                rows.append({'role':'image'})
            elif part.strip():
                if role == 'assistant' and part.startswith('MEDIA:'):
                    if rows and rows[-1]['role'] == 'assistant':
                        rows[-1]['text'] += '\n［対象外の添付］'
                        continue
                    part = '［対象外の添付］'
                rows.append({'role':role, 'text':part.strip()[:16000]})
    state = {'messages': rows[-60:], 'running': bool(snapshot.get('running'))}
    for q in snapshot.get('prompts') or []:
        if q.get('kind') == 'clarify':
            state['question'] = {k:q[k] for k in ('question','execution_generation','prompt_id','choices') if k in q}
            break
    return state


def command(state, body):
    text = body.get('text')
    if not isinstance(text,str) or not text.strip() or len(text)>4000:
        raise ValueError('invalid message')
    question = state.get('question')
    if question or body.get('prompt'):
        if not question or body.get('prompt') != question['prompt_id'] or body.get('generation') != question['execution_generation']:
            raise ValueError('stale question')
        return 'clarify.respond', dict(prompt_id=body['prompt'], execution_generation=body['generation'],answer=text)
    if state['running'] or not re.fullmatch('[0-9a-f-]{36}',body.get('id','')):
        raise ValueError('busy or missing submission ID')
    return 'prompt.submit', dict(text=text, input_id=body['id'])
