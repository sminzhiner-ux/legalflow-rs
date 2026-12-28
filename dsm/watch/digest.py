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
    elif "history" in turn:
        lines.append("На конец этого обхода оставались пропуски.")
    elif turn.get("paused"):
        lines.append("Проверка остановлена. Подтвердите доступ к КАД и дайте команду продолжить.")
    elif turn.get("interrupted"):
        lines.append("Обход прерван. Сверьте дела вручную.")
    elif turn.get("due"):
        lines.append("Повторная проверка в " + m.ts(turn["due"]) + " МСК.")
    else:
        lines.append("Остались пропуски. Сверьте дела вручную.")
    for i, uid in enumerate(gaps):
        last = progress.get(uid, {}).get("success")
        when = m.ts(last) + " МСК" if last else "ещё не было"
        reason = {"network": "сеть", "script": "сценарий страницы", "history": "неполная история",
                  "missing": "нет записи", "pause": "ограничение доступа",
                  "hearing": "сверьте дату с актом", "skipped": "не проверено"}
        why = reason.get(progress.get(uid, {}).get("status"), "нужна сверка")
        line = f"{scope[uid]['number']} · {why} · последняя полная проверка - {when}"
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


def prepare(m, turn):
    owner = m.verifybot()
    cfg = m.control()
    if (owner != cfg["owner"] or owner != turn["owner"] or cfg["since"] != turn["since"]
            or cfg["bot_sha"] != turn["bot_sha"]
            or ((m.W / "pause.json").exists() and not turn.get("paused"))):
        raise ValueError("Привязка изменилась")
    progress = turn["history"] if "history" in turn else m.read(m.W / "progress.json")
    text = render(m, turn, cfg["portfolio"], progress)
    return owner, text, hashlib.sha256((text or "").encode()).hexdigest()


def transmit(m, hist, turn):
    if turn.get("uncertain"):
        raise RuntimeError("Сверьте получение сводки")
    owner, text, digest = prepare(m, turn)
    state = m.W / "monitor.json"
    if text and digest != turn.get("delivered"):
        mid = turn.get("message")
        sent = mid and edit(m, owner, mid, text)
        if mid and not sent:
            # Пока Telegram отвечал, владелец мог отозвать доступ к делу.
            owner, text, digest = prepare(m, turn)
        if text and not sent:
            # При потере квитанции второй sendMessage мог бы создать дубль.
            turn["uncertain"] = True
            m.save(state, hist)
            result = m.api("sendMessage", dict(chat_id=owner, text=text, protect_content=True))
            turn["message"] = confirmed(result, owner)
            turn.pop("uncertain")
        turn["delivered"] = digest
    turn["pending"] = False
    hist["unfinished"] = [item for item in hist.get("unfinished", []) if item["pending"]]
    m.save(state, hist)


def deliver(m, hist):
    current = hist.get("digest", {})
    older = [t for t in hist.get("unfinished", []) if t["pending"]]
    hist["unfinished"] = older
    # За такт одна передача. После долгого простоя даём очереди новых
    # событий и почте отработать между попытками исправить старые итоги.
    turn = current if current.get("pending") and not current.get("uncertain") else None
    if turn is None:
        for i, item in enumerate(older):
            if not item.get("uncertain"):
                turn = older.pop(i)
                older.append(turn)
                break
    if turn:
        try:
            transmit(m, hist, turn)
        except Exception as error:
            raise RuntimeError("Сверьте состояние доставки сводки") from error
    if current.get("uncertain") or any(item.get("uncertain") for item in older):
        raise RuntimeError("Сверьте состояние доставки сводки")
