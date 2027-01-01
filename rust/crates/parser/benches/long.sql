SELECT /*+ MAX_EXECUTION_TIME(1000) */ c.customer_id, c.first_name, c.last_name, COUNT(DISTINCT o.order_id) AS orders,
       SUM(l.quantity * l.unit_price * (1 - l.discount)) AS revenue, MAX(o.created_at) AS last_order,
       CASE WHEN SUM(l.quantity * l.unit_price) > 10000 THEN 'gold' WHEN SUM(l.quantity * l.unit_price) > 1000 THEN 'silver' ELSE 'none' END AS level,
       ROW_NUMBER() OVER (PARTITION BY c.country ORDER BY SUM(l.quantity) DESC) AS place
FROM customers AS c
JOIN orders o ON o.customer_id = c.customer_id AND o.status IN ('paid', 'shipped', 'returned')
JOIN order_lines l ON l.order_id = o.order_id
LEFT JOIN (SELECT product_id, AVG(rating) AS rating FROM reviews WHERE created_at > '2026-01-01' GROUP BY product_id) r ON r.product_id = l.product_id
WHERE o.created_at BETWEEN '2026-01-01 00:00:00' AND '2026-12-31 23:59:59'
  AND (c.country = 'DE' OR c.country = 'FR' OR c.email LIKE '%@example.com')
  AND NOT EXISTS (SELECT 1 FROM blocked b WHERE b.customer_id = c.customer_id AND b.until > NOW())
  AND l.product_id NOT IN (SELECT product_id FROM products WHERE discontinued = 1 AND price < 9.99)
GROUP BY c.customer_id, c.first_name, c.last_name, c.country
HAVING SUM(l.quantity) >= 3 AND COUNT(*) > 1
ORDER BY revenue DESC, c.last_name ASC
LIMIT 100 OFFSET 20