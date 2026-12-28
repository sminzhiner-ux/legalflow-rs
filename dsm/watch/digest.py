"""Одна сводка временных пропусков за обход и его единственный повтор."""
import hashlib
import http.client
import json
import ssl


def render(m, turn, scope, progress):
    active = [uid for uid, number in turn["cases"].items()
              if uid in scope and scope[uid]["number"] == number]
    gaps = []
    for uid in active:
        item = progress.get(uid, {})
        if item.get("status") != "verified" or item["success"] < turn["start"]:
            gaps.append(uid)
    if not active or (not gaps and not turn.get("had_gaps")):
        return None
    lines = ["КАД · обход " + m.ts(turn["start"]) + " МСК",
             f"Проверено дел - {len(active) - len(gaps)} из {len(active)}."]
    if not gaps:
        lines.append("Все пропуски устранены.")
    elif turn.get("due"):
        lines.append("Повторная проверка в " + m.ts(turn["due"]) + " МСК.")
    else:
        lines.append("Остались пропуски. Сверьте дела вручную.")
    for i, uid in enumerate(gaps):
        last = progress.get(uid, {}).get("success")
        when = m.ts(last) + " МСК" if last else "ещё не было"
        line = f"{scope[uid]['number']} · последняя полная проверка - {when}"
        if sum(map(len, lines)) + len(lines) + len(line) > 3800:
            lines.append(f"Ещё дел с пропусками - {len(gaps) - i}.")
            break
        lines.append(line)
    return "\n".join(lines)


def confirmed(reply, owner, message=None):
    chat = reply["chat"]
    mid = reply["message_id"]
    if (chat.get("type") != "private" or chat.get("id") != owner
            or type(mid) is not int or mid <= 0 or (message is not None and mid != message)):
        raise ValueError("Нет подтверждения личного чата")
    return mid


def edit(m, owner, message, text):
    """Повтор редактирования того же сообщения безопасен при потере ответа."""
    token, cid = m.credentials()
    if cid != owner:
        raise ValueError("Привязка изменилась")
    body = json.dumps(dict(chat_id=cid, message_id=message, text=text)).encode()
    conn = http.client.HTTPSConnection("api.telegram.org", timeout=20,
                                       context=ssl.create_default_context())
    try:
        conn.request("POST", "/bot" + token + "/editMessageText", body=body,
                     headers={"Content-Type": "application/json"})
        res = conn.getresponse()
        obj = json.loads(res.read(1048576))
        if res.status == 200 and obj.get("ok") is True:
            confirmed(obj["result"], owner, message)
            return True
        if res.status == 400 and obj.get("error_code") == 400 and obj.get("ok") is False:
            reason = obj.get("description", "").lower()
            if reason.startswith("bad request: message is not modified"):
                return True
            if reason in ("bad request: message to edit not found",
                          "bad request: message can't be edited"):
                return False
        raise RuntimeError("Редактирование сводки не подтверждено")
    finally:
        conn.close()


def deliver(m, hist):
    turn = hist.get("digest")
    if not turn or not turn.get("pending"):
        return
    if turn.get("uncertain"):
        raise RuntimeError("Сверьте получение сводки")
    if (m.W / "pause.json").exists():
        return

    # В очереди нет готового текста. Заново сверяем состав и результат при выдаче.
    owner = m.verifybot()
    cfg = m.control()
    if (owner != cfg["owner"] or owner != turn["owner"] or cfg["since"] != turn["since"]):
        raise ValueError("Привязка изменилась")
    text = render(m, turn, cfg["portfolio"], m.read(m.W / "progress.json"))
    digest = hashlib.sha256((text or "").encode()).hexdigest()
    state = m.W / "monitor.json"
    if text and digest != turn.get("delivered"):
        mid = turn.get("message")
        if not mid or not edit(m, owner, mid, text):
            # При потере квитанции второй sendMessage мог бы создать дубль.
            turn["uncertain"] = True
            m.save(state, hist)
            result = m.api("sendMessage", dict(chat_id=owner, text=text, protect_content=True))
            turn["message"] = confirmed(result, owner)
            turn.pop("uncertain")
        turn["delivered"] = digest
    turn["pending"] = False
    m.save(state, hist)
