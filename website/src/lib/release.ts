// The latest GitHub release, read once per build. The Pages workflow passes its token so the build is not held up by
// the limit for anonymous requests; the page reads it again in the browser, so a new release shows without a rebuild.

// The repository on GitHub. The one place to change when it is named differently (and `base` in astro.config.mjs).
export const repo = 'Cacsjep/video-overlay-acap';
export const repoUrl = `https://github.com/${repo}`;
export const releasePage = `${repoUrl}/releases/latest`;

export type Asset = { name: string; size?: number; browser_download_url: string };
export type Release = { version: string; date: string; url: string; assets: Asset[] };

// The package of a release: the player, not the benchmark app that is released beside it. A signed build (the name starts with signed_, as Axis signing returns it, or ends in _signed.eap) wins over an unsigned one.
export const targets = [{ arch: 'aarch64', title: 'ARTPEC-8 (tested), ARTPEC-9' }] as const;

export function assetFor(assets: Asset[], arch: string): (Asset & { signed: boolean }) | undefined {
	const player = assets.filter((a) => /^(signed_)?video_overlay/i.test(a.name));
	const signed = player.find((a) => new RegExp(`^signed_.*_${arch}\.eap$|_${arch}_signed\.eap$`, 'i').test(a.name));
	if (signed) return { ...signed, signed: true };
	const plain = player.find((a) => new RegExp(`_${arch}\.eap$`, 'i').test(a.name));
	return plain && { ...plain, signed: false };
}

let cached: Promise<Release> | undefined;

export function latestRelease(): Promise<Release> {
	cached ??= load();
	return cached;
}

async function load(): Promise<Release> {
	try {
		const response = await fetch(`https://api.github.com/repos/${repo}/releases/latest`, {
			headers: {
				Accept: 'application/vnd.github+json',
				...(process.env.GITHUB_TOKEN ? { Authorization: `Bearer ${process.env.GITHUB_TOKEN}` } : {}),
			},
		});
		if (response.ok) {
			const r = await response.json();
			return { version: r.tag_name ?? '', date: (r.published_at ?? '').slice(0, 10), url: r.html_url ?? releasePage, assets: r.assets ?? [] };
		}
	} catch {
		// Offline, or no release yet: the page says so and links the releases page.
	}
	return { version: '', date: '', url: releasePage, assets: [] };
}
