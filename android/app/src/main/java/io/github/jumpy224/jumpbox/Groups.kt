package io.github.jumpy224.jumpbox

import org.json.JSONArray
import org.json.JSONObject

class Group(val id: Long, var name: String, var color: String, val private: Boolean, var collapsed: Boolean = false) {
    fun label() = name.ifEmpty { "Group" }
}

/** Tab groups, with the desktop's rules: a group's tabs stay together, and an empty group goes. */
class Groups(private val app: MainActivity) {
    val all = ArrayList<Group>()

    fun find(id: Long?) = all.firstOrNull { it.id == id }
    fun tabs(g: Group) = app.tabs.filter { it.group == g.id }

    fun create(tab: Tab, name: String): Group {
        // A colour that isn't taken yet, if there is one.
        val id = (all.maxOfOrNull { it.id } ?: 0) + 1
        val color = COLORS.keys.firstOrNull { c -> all.none { it.color == c } } ?: COLORS.keys.elementAt((id % COLORS.size).toInt())
        val g = Group(id, clean(name), color, tab.private)
        all.add(g)
        tab.group = g.id
        tidy()
        return g
    }

    fun move(tab: Tab, to: Group?) {
        if (to != null && to.private != tab.private) return
        val old = tab.group
        if (old == to?.id) return
        app.tabs.remove(tab)
        tab.group = to?.id
        // Joining: the end of that group. Leaving: just after the old one.
        val at = app.tabs.indexOfLast { it.group == (to?.id ?: old) }
        app.tabs.add(if (at < 0) app.tabs.size else at + 1, tab)
        tidy()
    }

    fun rename(g: Group, name: String) {
        g.name = clean(name)
        app.saveSoon()
    }

    fun ungroup(g: Group) {
        tabs(g).forEach { it.group = null }
        tidy()
    }

    fun close(g: Group) {
        // The one on screen last, so the others aren't loaded on the way.
        for (t in tabs(g).sortedBy { app.isActive(it) }) app.close(t)
    }

    /** Put each group's tabs together, where its first tab is, and drop empty groups. */
    fun tidy() {
        for (t in app.tabs) if (find(t.group) == null) t.group = null
        all.removeAll { g -> app.tabs.none { it.group == g.id } }
        val out = LinkedHashSet<Tab>()
        for (t in app.tabs) if (t.group == null) out.add(t) else app.tabs.filterTo(out) { it.group == t.group }
        app.tabs.clear()
        app.tabs.addAll(out)
        app.saveSoon()
    }

    /** Only groups with a tab in [kept]: private ones and empty tabs aren't saved. */
    fun json(kept: List<Tab>) = JSONArray().also { a ->
        for (g in all) if (kept.any { it.group == g.id }) {
            a.put(JSONObject().put("id", g.id).put("name", g.name).put("color", g.color).put("collapsed", g.collapsed))
        }
    }

    fun restore(a: JSONArray?) {
        for (i in 0 until (a?.length() ?: 0)) {
            val o = a!!.optJSONObject(i) ?: continue
            val color = o.optString("color").takeIf { it in COLORS } ?: "green"
            all.add(Group(o.optLong("id"), clean(o.optString("name")), color, false, o.optBoolean("collapsed")))
        }
    }

    private fun clean(s: String) = s.trim().filter { !it.isISOControl() }.take(80)

    companion object {
        /** The desktop's names and colours. */
        val COLORS = linkedMapOf(
            "green" to 0xff3ecf8e.toInt(), "cyan" to 0xff38bdf8.toInt(), "purple" to 0xffa78bfa.toInt(),
            "orange" to 0xfff0883e.toInt(), "red" to 0xfff87171.toInt(), "yellow" to 0xffe3c341.toInt(),
        )
    }
}
