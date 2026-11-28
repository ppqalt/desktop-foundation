// Time-based triangular reflection includes arbitrarily many collisions per frame.
function reflect(origin, velocity, seconds, extent) {
    if (extent <= 0)
        return { position: 0, collisions: 0 };
    const distance = Math.max(0, origin) + Math.abs(velocity) * Math.max(0, seconds);
    const segment = Math.floor(distance / extent);
    const remainder = distance - segment * extent;
    return { position: segment % 2 ? extent - remainder : remainder, collisions: segment };
}
function dvd(seconds, width, height, logoWidth, logoHeight, speed, seed) {
    const x = reflect((width - logoWidth) * (0.17 + seed * 0.0005), speed, seconds, width - logoWidth);
    const y = reflect((height - logoHeight) * (0.31 + seed * 0.0005), speed * 0.73, seconds, height - logoHeight);
    return { x: x.position, y: y.position, collisions: x.collisions + y.collisions };
}
