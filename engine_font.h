#pragma once

// Covers one font the renderer creates for itself, which must reach GDI
// unsubstituted. FONT_MAGIC_NUMBER marks such a request for every core in the
// process, but each hook that recognizes the mark has to clear it before GDI sees
// it. The scope lets this core know its own request after another core's hook ran
// first; without it the two hooks take each other's requests for ordinary fonts and
// recurse.
class CEngineFontRequest
{
public:
	CEngineFontRequest() : m_previous(Requested()) { Requested() = true; }
	~CEngineFontRequest() { Requested() = m_previous; }
	CEngineFontRequest(const CEngineFontRequest&) = delete;
	CEngineFontRequest& operator=(const CEngineFontRequest&) = delete;

	// True once per request: a font another core creates further down the hook chain
	// is not this core's.
	static bool Take()
	{
		const bool requested = Requested();
		Requested() = false;
		return requested;
	}

private:
	static bool& Requested()
	{
		static thread_local bool requested = false;
		return requested;
	}

	bool m_previous;
};
